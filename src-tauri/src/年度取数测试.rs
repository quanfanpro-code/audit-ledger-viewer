use super::*;
use serde_json::json;

#[test]
fn 原账查阅_年度只取原表区间且不依赖体检() {
    let mut c = fresh();
    save(&mut c, vec![
        sheet("余额","期间,科目编码,科目名称,年初余额,累计借方,累计贷方,期末余额\n202611,1002,银行存款,100,60,0,160\n202611,4001,实收资本,-100,0,60,-160"),
        sheet("序时账","日期,凭证号,科目编码,科目名称,借方,贷方\n20260101,1,1002,银行存款,8,0\n20261201,2,1002,存款新名,9,0")
    ]);
    let read = |to| {
        query(
            &c,
            &serde_json::from_value(json!({
                "page":"余额","from":202601,"to":to,"balanceMode":"原表"
            }))
            .unwrap(),
        )
        .unwrap()
    };
    for to in [202611, 202612] {
        let t = read(to);
        assert_eq!(t.rows.len(), 2);
        assert_eq!(
            &t.rows[0][4..10],
            ["借", "100.00", "60.00", "0.00", "借", "160.00"]
        );
        assert_eq!(
            &t.rows[1][4..10],
            ["贷", "100.00", "0.00", "60.00", "贷", "160.00"]
        );
        assert_eq!(t.rows[0][1], "银行存款");
        assert_eq!(t.meta["balanceRange"]["to"], 202611);
        assert_eq!(t.meta["fullTotals"]["dr"], "60.00");
        assert!(t.rows[0][13].contains("202611"));
        assert_eq!(t.rows[0][15], "2");
    }
    let verify_selection = |t, source: &str| {
        let sel = exporter::Selection::new(&c, Arc::new(t), &[[0, 0, 0, 13]], "选区").unwrap();
        let text = sel.copy(&c, 0).unwrap();
        assert_eq!(text.trim().split('\t').nth(13), Some(source));
        let bytes = sel.render(&c, false, |_| Ok(())).unwrap();
        let p = path("xlsx");
        fs::write(&p, bytes).unwrap();
        let sheets = super::read(&p).unwrap();
        assert!(sheets[0]
            .rows
            .iter()
            .any(|row| row.iter().any(|v| v == source)));
    };
    let rows = read(202612).rows;
    c.execute_batch("DELETE FROM issues").unwrap();
    db::put(&c, db::balance::OPTION, "1").unwrap();
    assert_eq!(read(202612).rows, rows);
    verify_selection(read(202612), "2026年1至11月（202611）原表");
    c.execute_batch("UPDATE entries SET rawp='2026',p=202612,dr=NULL WHERE k='B'")
        .unwrap();
    let t = read(202612);
    assert_eq!(t.meta["balanceRange"]["rawPeriod"], "2026");
    assert!(t.meta["balanceRange"]["to"].is_null());
    assert!(!t.rows[0][13].contains("12月"));
    assert_eq!(&t.rows[0][5..10], ["100.00", "", "0.00", "借", "160.00"]);
    assert!(t.meta["fullTotals"]["dr"].is_null());
    assert_eq!(t.meta["fullTotals"]["cr"], "60.00");
    verify_selection(t, "2026年度原表");
}

#[test]
fn 原账查阅_辅助展开只取所选区间() {
    let mut c = fresh();
    save(&mut c,vec![
        sheet("余额","期间,科目编码,科目级次,客户,年初余额,累计借方,累计贷方,期末余额\n202611,1122,1,,0,1,0,1\n202611,1122,,甲,0,1,0,1"),
        sheet("序时账","日期,凭证号,科目编码,科目名称,借方,贷方,客户\n20261101,1,1122,应收账款,2,0,丙\n20261201,1,1122,应收账款,5,0,乙")]);
    let value =
        db::balance::aux_children_for(&c, "1122", 202601, 202612, "客户", "202601:202611").unwrap();
    assert_eq!(value["rows"].as_array().unwrap().len(), 1, "{value}");
    assert_eq!(value["rows"][0]["name"], "甲");
    assert_eq!(value["rows"][0]["dr"], "1.00");
    assert_eq!(value["diff"]["dr"], "0.00");
    c.execute_batch("UPDATE entries SET firstp=202611 WHERE k='H'")
        .unwrap();
    let value =
        db::balance::aux_children_for(&c, "1122", 202601, 202612, "客户", "202601:202611").unwrap();
    assert_eq!(value["rows"].as_array().unwrap().len(), 1, "{value}");
    assert_eq!(value["rows"][0]["name"], "丙");
    assert_eq!(value["rows"][0]["dr"], "2.00");
    assert!(value["rows"][0]["closing"].is_null());
    assert_eq!(value["diff"]["dr"], "-1.00");
    assert!(value["missingBalanceReason"]
        .as_str()
        .unwrap()
        .contains("仅列分录发生额"));
}

#[test]
fn 原账查阅_明细可选滚算且无分录月不打断() {
    let mut c = fresh();
    save(&mut c,vec![
        sheet("余额","期间,科目编码,科目名称,年初余额,累计借方,累计贷方,期末余额\n202611,1002,银行存款,100,60,0,160"),
        sheet("序时账","日期,凭证号,科目编码,科目名称,借方,贷方\n20260101,1,1002,银行存款,8,0\n20260301,2,1002,银行存款,9,0")
    ]);
    let read = |running, from| {
        query(
            &c,
            &serde_json::from_value(json!({
                "page":"明细","from":from,"to":202603,"code":"1002","runningBalance":running
            }))
            .unwrap(),
        )
        .unwrap()
        .ids
        .into_iter()
        .map(|x| x.1)
        .collect::<Vec<_>>()
    };
    assert_eq!(read(true, 202601), [Some(1080000), Some(1170000)]);
    assert_eq!(read(true, 202603), [Some(1170000)]);
    assert_eq!(read(false, 202601), [None, None]);
    let march = |running| {
        monthly::read(
            &c,
            &json!({
                "from":202603,"to":202603,"code":"1002","runningBalance":running
            }),
        )
        .unwrap()[0]
            .clone()
    };
    assert_eq!(march(false)[6], "9.00");
    assert_eq!(march(false)[10], "");
    assert_eq!(march(true)[10], "117.00");
}

#[test]
fn 原账查阅_仅年度表可查全年不能当十二月发生额() {
    let mut c = fresh();
    save(&mut c,vec![sheet("余额","期间,科目编码,科目名称,年初余额,累计借方,累计贷方,期末余额\n202612,1002,银行存款,100,60,0,160\n202612,6001,主营业务收入,0,0,60,-60")]);
    c.execute_batch("UPDATE entries SET rawp='2026' WHERE k='B'")
        .unwrap();
    let r = reports::run(&mut c, &json!({"from":202601,"to":202612,"readOnly":true})).unwrap();
    assert_eq!(r["coverage"]["ok"], true);
    assert!(
        r["income"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v[0] == "营业收入" && v[1] == "60.00"),
        "{}",
        r["trace"]
    );
    assert!(!r["trace"].to_string().contains("202612 余额表"));
    let p = analysis::report_period(&c, &json!({"from":202612,"to":202612})).unwrap();
    assert!(!p.ok);
    let p = analysis::report_period(&c, &json!({"from":202601,"to":202612})).unwrap();
    assert!(p.ok);
    assert!(!p.label.contains("12月"));
    let month = monthly::read(
        &c,
        &json!({"from":202612,"to":202612,"runningBalance":false}),
    )
    .unwrap();
    assert!(month
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r[6] == "" && r[7] == "" && r[10] == ""));
}

fn 年账() -> Connection {
    let mut c = fresh();
    let mut j = String::from("日期,凭证号,科目编码,科目名称,借方,贷方,客户");
    for m in 1..=12 {
        j.push_str(&format!(
            "\n2026{m:02}01,1,1002.01,银行存款,10,0,\n2026{m:02}01,1,6001,主营业务收入,0,10,甲"
        ));
    }
    j.push_str("\n20260202,2,6601.09,销售费用,1,0,\n20260202,2,1002.01,银行存款,0,1,\n20260302,3,6601.09,销售费用,-1,0,\n20260302,3,1002.01,银行存款,0,-1,");
    save(
        &mut c,
        vec![
            sheet("序时账", &j),
            sheet(
                "余额",
                "期间,科目编码,科目名称,年初余额,累计借方,累计贷方,期末余额
202612,1002,银行存款,100,120,0,220
202612,1002.01,银行存款,100,120,0,220
202612,1122,应收账款,5,0,0,5
202612,4001,实收资本,-105,0,0,-105
202612,6001,主营业务收入,0,0,120,-120
202612,6601,销售费用,0,0,0,0
202612,6601.01,销售费用,0,0,0,0
202612,2231,应付利息,0,0,0,0
202612,2232,应付股利,0,0,0,0",
            ),
        ],
    );
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price) VALUES
        ('H',202612,'202612',202601,0,'1122','应收账款','客户:乙',50000,0,0,50000,1,1,'','',''),
        ('H',202612,'202612',202601,0,'6001','主营业务收入','客户:甲',0,0,1200000,-1200000,1,2,'','','');
        UPDATE entries SET src=(SELECT src FROM entries WHERE k='B' LIMIT 1) WHERE k='H'").unwrap();
    assert!(!db::balance::enabled(&c).unwrap());
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM issues WHERE item='红冲归零'"),
        1
    );
    c
}

#[test]
fn 原账查阅_原级次优先且期间独立切换() {
    let c = fresh();
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,code,name,extra,dims,opening,dr,cr,closing,src,line,cover) VALUES
        ('B',0,'无期间',0,'9999','未注明','','',0,0,0,0,1,1,0),
        ('B',202611,'202611',202601,'1002','银行存款','1','',80000,20000,0,100000,2,2,0),
        ('B',202611,'202611',202601,'10021','甲户','2','',80000,NULL,NULL,100000,2,3,0),
        ('B',202611,'202611',202601,'100201','乙户','1','',0,0,0,0,2,4,0),
        ('B',202611,'202611',202611,'1002','银行存款','1','',90000,10000,0,100000,2,2,0),
        ('B',202612,'2026',202601,'1002','银行存款','1','',80000,30000,0,110000,3,2,0)").unwrap();
    assert_eq!(
        db::balance::bounds(&c, &q("余额")).unwrap(),
        (202601, 202612)
    );
    let read =
        |key, level| {
            query(&c,&serde_json::from_value(json!({
        "page":"余额","balanceMode":"原表","balanceRangeKey":key,"level":level,"full":true
    })).unwrap()).unwrap()
        };
    let annual = read("", 1);
    assert_eq!(annual.meta["balanceRanges"].as_array().unwrap().len(), 3);
    assert_eq!(annual.meta["balanceRange"]["label"], "2026年度");
    assert_eq!(annual.rows[0][9], "11.00");
    let ytd = read("202601:202611", 1);
    assert_eq!(ytd.rows.len(), 2);
    assert_eq!(ytd.meta["fullTotals"]["dr"], "2.00");
    assert_eq!(ytd.meta["fullTotals"]["closingDr"], "10.00");
    let detail = read("202601:202611", 2);
    assert_eq!(detail.rows[1][1], "银行存款/甲户");
    assert_eq!(detail.rows[1][6], "");
    assert_eq!(detail.rows[2][1], "乙户");
    assert_eq!(read("202611:202611", 1).rows[0][5], "9.00");
}

#[test]
fn 原账查阅_两套辅助明细独查且原表分项不抵销() {
    let c = fresh();
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,code,name,dims,opening,dr,cr,closing,src,line,cover,day,link) VALUES
        ('J',202601,'202601',202601,'1122','应收账款','客户:甲',NULL,10000,0,NULL,1,2,0,'2026-01-01',NULL),
        ('A',202601,'202601',202601,'1122','应收账款','客户:甲；项目:一',NULL,10000,0,NULL,2,2,0,'2026-01-01',1),
        ('H',202601,'202601',202601,'1122','应收账款','客户:甲',0,10000,0,10000,3,2,0,'',NULL),
        ('H',202601,'202601',202601,'1122','应收账款','客户:甲；项目:一',0,10000,0,10000,3,3,0,'',NULL)").unwrap();
    for (source, id) in [("主账", 1), ("辅助账", 2)] {
        let t = query(
            &c,
            &serde_json::from_value(json!({
                "page":"辅助明细","auxSource":source,"runningBalance":false
            }))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(t.ids, [(id, None)]);
    }
    let t = query(
        &c,
        &serde_json::from_value(json!({
            "page":"辅助余额","balanceMode":"原表"
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(t.rows.len(), 2);
    assert_ne!(t.row_ids[0], t.row_ids[1]);
}

#[test]
fn 原账查阅_未归属保留小计且两表各列取数说明() {
    let mut c = fresh();
    save(&mut c,vec![sheet("余额","期间,科目编码,科目名称,年初余额,累计借方,累计贷方,期末余额\n202609,1002,银行存款,100,90,0,190\n202609,6001,主营业务收入,0,0,90,-90\n202609,9999,待查,-100,0,0,-100")]);
    let a = json!({"from":202601,"to":202609,"readOnly":true});
    let r = reports::run(&mut c, &a).unwrap();
    assert_eq!(r["coverage"]["ok"], true);
    let amount = |kind: &str, name: &str| {
        r[kind]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x[0] == name)
            .unwrap()
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .clone()
    };
    assert_eq!(amount("balance", "资产合计"), "");
    assert_eq!(amount("balance", "已归属资产小计"), "190.00");
    assert_eq!(amount("income", "营业收入"), "90.00");
    c.execute_batch("UPDATE entries SET closing=-900000 WHERE code='9999'; UPDATE entries SET code='4001',name='实收资本' WHERE code='9999'").unwrap();
    let r = reports::run(&mut c, &a).unwrap();
    assert!(r["balanceWarnings"].to_string().contains("资产负债表不平"));
    assert!(!r["incomeWarnings"].to_string().contains("资产负债表不平"));
}

#[test]
fn 中期账表共用年初且不引入以后月份() {
    let mut c = 年账();
    let m = monthly::read(
        &c,
        &json!({"from":202601,"to":202612,"code":"1002","mode":"continuous"}),
    )
    .unwrap();
    let rows = m["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 12);
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(row[6], "10.00");
        let end = 110 + i * 10 - usize::from(i == 1);
        assert_eq!(row[10], format!("{end}.00"));
    }
    for (page, code, end) in [("明细", "1002", 1600000), ("辅助明细", "6001", -600000)] {
        let t = query(
            &c,
            &Query {
                from: 202601,
                to: 202606,
                code: code.into(),
                ..q(page)
            },
        )
        .unwrap();
        assert_eq!(t.ids.last().unwrap().1, Some(end));
    }
    let a = json!({"from":202606,"to":202606,"reclass":true});
    let report = reports::run(&mut c, &a).unwrap();
    assert_eq!(
        report["checks"].as_array().unwrap().last().unwrap()[6],
        "0.00"
    );
    let d = analysis::Suite::build(
        &mut c,
        &json!({"kind":0,"from":202606,"to":202606,"structureCategory":"资产结构"}),
    )
    .unwrap();
    assert_eq!(
        d.options["structure"]["values"]
            .as_array()
            .unwrap()
            .last()
            .unwrap(),
        165.0
    );
}

#[test]
fn 无发生分户可选可查() {
    let mut s = workspace::Session::default();
    s.db = Some(年账());
    let a = json!({"q":{"page":"辅助余额","from":202606,"to":202606,"code":"1122"},"dim":"客户"});
    let v = s
        .act("auxDirectory", a, &workspace::Desk::default())
        .unwrap();
    assert_eq!(v["items"], json!(["乙"]));
    let t = query(
        s.db.as_ref().unwrap(),
        &serde_json::from_value(
            json!({"page":"辅助余额","from":202606,"to":202606,"dimFilters":[["客户","乙"]]}),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(&t.rows[0][5..10], ["5.00", "0.00", "0.00", "借", "5.00"]);
}

#[test]
fn 红冲按月份滚算并核对真实零发生() {
    let c = 年账();
    for (p, dr, end) in [
        (202602, "1.00", "1.00"),
        (202603, "-1.00", "0.00"),
        (202606, "0.00", "0.00"),
        (202612, "0.00", "0.00"),
    ] {
        let t = query(
            &c,
            &Query {
                from: p,
                to: p,
                level: 99,
                ..q("余额")
            },
        )
        .unwrap();
        let r = t.rows.iter().find(|r| r[0] == "6601.09").unwrap();
        assert_eq!((&r[6][..], &r[9][..]), (dr, end));
        assert_eq!(t.info()["fullTotals"]["balanced"], true);
    }
}

#[test]
fn 应付利息股利按适用制度列报() {
    let mut c = 年账();
    for (v, interest, dividend) in [
        ("一般企业·新准则", "其他应付款", "其他应付款"),
        ("一般企业·2026列报", "其他应付款", "其他应付款"),
        ("一般企业·旧准则", "应付利息", "应付股利"),
        ("小企业会计准则", "应付利息", "应付利润"),
    ] {
        db::put(&c, "制度:2026", v).unwrap();
        let r = reports::run(&mut c, &json!({"from":202601,"to":202612})).unwrap();
        assert_eq!(r["accounts"]["2231"]["item"], interest);
        assert_eq!(r["accounts"]["2232"]["item"], dividend);
    }
}

fn 映射报表(制度: &str, 明细: &str, 月: i64) -> serde_json::Value {
    let mut c = fresh();
    save(
        &mut c,
        vec![sheet(
            "余额",
            &format!("期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n{明细}"),
        )],
    );
    db::put(&c, &format!("制度:{}", 月 / 100), 制度).unwrap();
    reports::run(&mut c, &json!({"from":月,"to":月})).unwrap()
}

#[test]
fn 各制度归零时按编码区分成本与损益() {
    for v in reports::VERSIONS.as_object().unwrap().keys() {
        let 月 = if v == "民非·原制度" {
            202501
        } else {
            202601
        };
        let 明细 = ["1999", "2999", "3999", "4999", "5999", "6999"]
            .map(|code| format!("{月},{code},测试项目,0,1,1,0"))
            .join("\n");
        let r = 映射报表(v, &明细, 月);
        let 待映射: Vec<_> = r["pending"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["code"].as_str().unwrap())
            .collect();
        let 预期 = match v.as_str() {
            "民非·原制度" | "民非·2026新制度" => vec!["4999", "5999", "6999"],
            "小企业会计准则" | "农村集体经济组织" => vec!["5999", "6999"],
            _ => vec!["6999"],
        };
        assert_eq!(待映射, 预期, "{v}");
    }
}

#[test]
fn 成本默认按名称和企业编码归入存货() {
    let r = 映射报表(
        "一般企业·新准则",
        "202601,5502,制造费用,0,2,0,2
202601,5503,劳务成本,0,3,0,3
202601,5001.01,甲,0,4,0,4
202601,5101.01,乙,0,5,0,5
202601,5201.01,丙,0,6,0,6",
        202601,
    );
    for code in ["5502", "5503", "5001.01", "5101.01", "5201.01"] {
        assert_eq!(r["accounts"][code]["item"], "存货", "{code}");
    }
}

#[test]
fn 成本归零免映射但非零余额必须待映射() {
    for (贷, 期末) in [(10, 0), (9, 1)] {
        let r = 映射报表(
            "一般企业·新准则",
            &format!("202601,5501,服务成本,0,10,{贷},{期末}"),
            202601,
        );
        assert_eq!(r["names"]["5501"], "服务成本");
        assert_eq!(r["pending"].as_array().unwrap().is_empty(), 期末 == 0);
        assert_eq!(r["incomePending"], false);
        assert!(r["reliability"]["5501"]["opening"].is_null());
        if 期末 == 0 {
            assert!(r["reliability"]["5501"].is_null());
            assert!(!r["warnings"].to_string().contains("5501"));
        }
    }
}

#[test]
fn 成本年中已结清仍保留非零年初待映射() {
    let r = 映射报表(
        "一般企业·新准则",
        "202601,5501,服务成本,10,0,10,0\n202602,5501,服务成本,0,2,2,0",
        202602,
    );
    assert_eq!(r["pending"][0]["code"], "5501");
    assert_eq!(r["pending"][0]["opening"], "0.00");
    assert_eq!(r["incomePending"], false);
}

#[test]
fn 成本缺年初或期末余额不能按零免映射() {
    let mut c = fresh();
    save(
        &mut c,
        vec![sheet(
            "余额",
            "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额
202601,5501,一月项目,0,2,2,0
202602,5502,二月项目,0,3,3,0",
        )],
    );
    let r = reports::run(&mut c, &json!({"from":202601,"to":202602})).unwrap();
    let pending = r["pending"].as_array().unwrap();
    for (code, key) in [("5501", "closing"), ("5502", "opening")] {
        let a = pending.iter().find(|a| a["code"] == code).unwrap();
        assert!(a[key].is_null(), "{a}");
        assert_eq!(r["reliability"][code][key], "缺依据");
    }
}

#[test]
fn 成本编码中损益或研发字样不得按资产免映射() {
    for 名称 in ["待核损益", "研发支出", "费用化支出"] {
        let r = 映射报表(
            "一般企业·新准则",
            &format!("202601,5501,{名称},0,3,3,0"),
            202601,
        );
        assert_eq!(r["pending"][0]["code"], "5501", "{名称}");
        assert_eq!(r["incomePending"], true, "{名称}");
    }
}

#[test]
fn 年中映射预览按实际期末余额计算变动() {
    let mut c = fresh();
    save(
        &mut c,
        vec![sheet(
            "余额",
            "期间,科目编码,科目名称,年初余额,累计借方,累计贷方,期末余额
202611,5501,服务成本,0,8,0,8",
        )],
    );
    let req = json!({"year":2026,"from":202601,"to":202611,"version":"一般企业·新准则","patch":{"5501":"存货"}});
    let preview = reports::preview_mapping_change(&mut c, &req).unwrap();
    assert!(
        preview["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["item"] == "存货" && x["after"] == "8.00"),
        "{preview}"
    );
}

#[test]
fn 损益全零免映射有发生须核实并区分制度() {
    for (制度, 编码) in [
        ("一般企业·新准则", "6999"),
        ("小企业会计准则", "5001.01"),
        ("民非·2026新制度", "4999"),
        ("农村集体经济组织", "5999"),
    ] {
        for 发生 in [0, 7] {
            let r = 映射报表(
                制度,
                &format!("202601,{编码},自定义项目,0,{发生},{发生},0"),
                202601,
            );
            assert!(r["accounts"][编码].is_null(), "{制度}");
            assert_eq!(
                r["pending"].as_array().unwrap().is_empty(),
                发生 == 0,
                "{制度}"
            );
            assert_eq!(r["incomePending"], 发生 != 0, "{制度}");
        }
    }
}

#[test]
fn 无关待映射不截断已核实的营业收入() {
    let mut c = 年账();
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price) VALUES
        ('B',202612,'202612',202601,0,'9999','其他待核项目','',0,10000,10000,0,1,3,'','','')").unwrap();
    let r = reports::run(&mut c, &json!({"from":202601,"to":202612})).unwrap();
    assert_eq!(r["incomePending"], true);
    let a = json!({"kind":7,"rank":"销售收入","rankMode":"per_year","from":202601,"to":202612});
    let s = analysis::Suite::build(&mut c, &a).unwrap();
    assert_eq!(
        s.options["rankings"].as_array().unwrap().last().unwrap()["concentration"][0],
        1.0
    );
}

fn 分户红冲() -> Connection {
    let c = 年账();
    c.execute_batch("INSERT INTO entries(k,p,rawp,day,word,no,v,code,name,memo,dr,dims,main,party,qty,unit,price,fx,src,line,extra)
        VALUES ('J',202602,'202602','2026-02-03','记','5','v5','1122','应收账款','收',70000,'客户:丙','丙','丙','','','','',1,1,''),
        ('J',202608,'202608','2026-08-03','记','6','v6','1122','应收账款','冲',-70000,'客户:丙','丙','丙','','','','',1,2,'');
        INSERT INTO flows SELECT * FROM monthly WHERE code='1122'").unwrap();
    db::audit::refresh_where(&c, "1").unwrap();
    c
}

#[test]
fn 首批_十月累计已覆盖的唯一分户可冲净() {
    let c = 分户红冲();
    c.execute_batch(
        "UPDATE entries SET p=202610,rawp='202610',cover=0 WHERE k IN ('H','B') AND code='1122'",
    )
    .unwrap();
    let t = query(
        &c,
        &Query {
            from: 202601,
            to: 202610,
            code: "1122".into(),
            ..q("辅助余额")
        },
    )
    .unwrap();
    assert_eq!(
        t.rows.iter().find(|r| r[3] == "客户:丙").unwrap()[9],
        "0.00"
    );
    c.execute_batch("UPDATE entries SET firstp=202602 WHERE k IN ('H','B') AND code='1122'")
        .unwrap();
    let t = query(
        &c,
        &Query {
            from: 202602,
            to: 202610,
            code: "1122".into(),
            ..q("辅助余额")
        },
    )
    .unwrap();
    assert_eq!(
        t.rows.iter().find(|r| r[3] == "客户:丙").unwrap()[9],
        "0.00"
    );
}

#[test]
fn 红冲分户年中有余额但全年归零不应阻断重分类() {
    let mut c = 分户红冲();
    c.execute_batch(
        "UPDATE entries SET dims='客户:丙；员工:丁；项目编号:一' WHERE v IN ('v5','v6')",
    )
    .unwrap();
    let r = reports::run(&mut c, &json!({"from":202601,"to":202612,"reclass":true})).unwrap();
    assert_eq!(r["reliability"]["1122"]["reclass"], "有效数值");
    assert_eq!(
        r["balance"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r[0] == "平衡差额")
            .unwrap()[2],
        "0.00"
    );
}

#[test]
fn 单月利润表复用红冲证据且十二月合计等于全年() {
    let mut c = 年账();
    let mut sum = 0;
    for p in 202601..=202612 {
        let r = reports::run(&mut c, &json!({"from":p,"to":p})).unwrap();
        let value = |name: &str| {
            let row = r["income"]
                .as_array()
                .unwrap()
                .iter()
                .find(|x| x[0] == name)
                .unwrap();
            importer::parse::amount(row[1].as_str().unwrap())
                .unwrap()
                .unwrap()
        };
        let fee = match p {
            202602 => 10000,
            202603 => -10000,
            _ => 0,
        };
        assert_eq!(value("销售费用"), fee);
        assert_eq!(value("净利润"), 100000 - fee);
        sum += value("净利润");
    }
    let r = reports::run(&mut c, &json!({"from":202601,"to":202612})).unwrap();
    assert_eq!(
        r["income"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x[0] == "净利润")
            .unwrap()[1],
        db::query::money(sum)
    );
}

#[test]
fn 分户红冲须同时核平主账分户和逐户全年借贷() {
    let c = 分户红冲();
    let row = || {
        query(
            &c,
            &Query {
                from: 202606,
                to: 202606,
                code: "1122".into(),
                ..q("辅助余额")
            },
        )
        .unwrap()
        .rows
        .into_iter()
        .find(|r| r[3] == "客户:丙")
        .unwrap()
    };
    assert_eq!(&row()[5..10], ["7.00", "0.00", "0.00", "借", "7.00"]);
    let cross =
        db::balance::party_cross_summary(&c, &json!({"from":202606,"to":202606,"party":"丙"}))
            .unwrap();
    assert_eq!(cross["totals"]["closingDr"], "7.00");
    let mut s = workspace::Session::default();
    s.db = Some(db::open(c.path().unwrap().as_ref()).unwrap());
    let dir = s
        .act(
            "auxDirectory",
            json!({"q":{"page":"辅助余额","from":202606,"to":202606,
        "code":"1122"},"dim":"客户"}),
            &workspace::Desk::default(),
        )
        .unwrap();
    assert!(dir["items"].as_array().unwrap().iter().any(|v| v == "丙"));
    c.execute_batch("UPDATE entries SET opening=60000 WHERE k='H' AND code='1122'")
        .unwrap();
    assert_eq!(row()[9], "");
}

#[test]
fn 无上级原表按直接下级汇总且缺期初不推零() {
    let mut c = fresh();
    save(
        &mut c,
        vec![sheet(
            "余额",
            "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额
202601,1002.01.01,银行存款,10,3,0,13
202601,1002.01.02,银行存款,5,0,2,3",
        )],
    );
    let row = || {
        query(
            &c,
            &Query {
                from: 202601,
                to: 202601,
                ..q("余额")
            },
        )
        .unwrap()
        .rows
        .remove(0)
    };
    assert_eq!(&row()[5..10], ["15.00", "3.00", "2.00", "借", "16.00"]);
    c.execute_batch("UPDATE entries SET opening=NULL WHERE code='1002.01.02'")
        .unwrap();
    assert_eq!(row()[5], "");
}

#[test]
fn 原始月逐笔余额跨过已核实的无发生月份() {
    let c = 年账();
    c.execute_batch(
        "UPDATE entries SET code='1002.02' WHERE k='J' AND code='1002.01' AND p=202604;
        UPDATE flows SET code='1002.02' WHERE code='1002.01' AND p=202604;
        UPDATE entries SET dr=1100000,closing=2100000 WHERE k='B' AND code='1002.01'",
    )
    .unwrap();
    let t = query(
        &c,
        &Query {
            code: "1002.01".into(),
            exact_code: true,
            raw_period: "202606".into(),
            ..q("明细")
        },
    )
    .unwrap();
    assert_eq!(t.ids.last().unwrap().1, Some(1500000));
}

#[test]
fn 累计表冲突或缺月不作中期余额依据() {
    let c = 年账();
    let row = || {
        query(
            &c,
            &Query {
                from: 202606,
                to: 202606,
                code: "1002.01".into(),
                ..q("余额")
            },
        )
        .unwrap()
        .rows
        .remove(0)
    };
    c.execute_batch("UPDATE entries SET opening=900000,closing=2100000 WHERE k='B' AND code='1002.01';
        INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price)
        VALUES ('B',202609,'202609',202601,0,'1002.01','银行存款','',1000000,900000,0,1900000,1,1,'','','');
        UPDATE entries SET src=(SELECT src FROM entries WHERE k='B' AND p=202612 LIMIT 1) WHERE k='B' AND p=202609").unwrap();
    db::audit::refresh_where(&c, "1").unwrap();
    assert_eq!(row()[5], "");
    assert_eq!(row()[9], "");
    c.execute_batch("UPDATE entries SET opening=1000000,closing=2200000 WHERE k='B' AND code='1002.01' AND p=202612;
        UPDATE flows SET p=202504 WHERE p=202604").unwrap();
    db::audit::refresh_where(&c, "1").unwrap();
    assert_eq!(row()[9], "");
}

#[test]
fn 合计分开核对且未知不算差额() {
    let c = 年账();
    c.execute_batch("UPDATE entries SET opening=NULL WHERE k='B' AND code='1002.01'")
        .unwrap();
    let v = query(
        &c,
        &Query {
            from: 202601,
            to: 202612,
            ..q("余额")
        },
    )
    .unwrap()
    .info();
    let t = &v["fullTotals"];
    assert_eq!(t["movementBalanced"], true);
    assert_eq!(t["closingBalanced"], true);
    assert!(t["openingBalanced"].is_null());
    assert_eq!(t["parentChildDiff"], json!([]));
}

#[test]
fn 缺二月原始凭证中断逐笔和发生核对直到独立期初() {
    let mut c = fresh();
    save(
        &mut c,
        vec![
            sheet(
                "序时账",
                "日期,凭证号,科目编码,科目名称,借方,贷方
20260101,1,1002,银行存款,10,0
20260101,1,6001,主营业务收入,0,10
20260301,1,1002,银行存款,10,0
20260301,1,6001,主营业务收入,0,10
20260401,1,1002,银行存款,5,0
20260401,1,6001,主营业务收入,0,5",
            ),
            sheet(
                "余额",
                "期间,科目编码,科目名称,年初余额,累计借方,累计贷方,期末余额
202612,1002,银行存款,100,75,0,175
202612,6001,主营业务收入,0,0,75,-75",
            ),
        ],
    );
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM entries WHERE k='J' AND p=202602"),
        0
    );
    let detail = |to| {
        query(
            &c,
            &Query {
                from: 202601,
                to,
                code: "1002".into(),
                ..q("明细")
            },
        )
        .unwrap()
        .ids
        .into_iter()
        .map(|x| x.1)
        .collect::<Vec<_>>()
    };
    let t = query(
        &c,
        &Query {
            from: 202601,
            to: 202603,
            ..q("余额")
        },
    )
    .unwrap();
    let v = t.info();
    assert_eq!(t.rows.iter().find(|r| r[0] == "1002").unwrap()[6], "20.00");
    assert_eq!(
        (detail(202603), &v["fullTotals"]["movementBalanced"]),
        (vec![Some(1100000), None], &serde_json::Value::Null)
    );
    assert_eq!(v["fullTotals"]["complete"], false);
    assert!(v["filteredTotals"]["movementBalanced"].is_null());
    assert!(t.note.contains("发生额资料不全"));
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price)
        VALUES ('B',202604,'202604',202604,0,'1002','银行存款','',1700000,50000,0,1750000,1,3,'','','')").unwrap();
    assert_eq!(detail(202604), [Some(1100000), None, Some(1750000)]);
}

#[test]
fn 缺十二月时调整期不能续算或证明发生额完整() {
    let mut c = fresh();
    save(
        &mut c,
        vec![
            sheet(
                "序时账",
                "期间,日期,凭证号,科目编码,科目名称,借方,贷方
202611,20261101,1,1002,银行存款,10,0
202611,20261101,1,6001,主营业务收入,0,10
202613,20261231,2,1002,银行存款,5,0
202613,20261231,2,6001,主营业务收入,0,5",
            ),
            sheet(
                "余额",
                "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额
202611,1002,银行存款,100,10,0,110
202611,6001,主营业务收入,-100,0,10,-110",
            ),
        ],
    );
    assert!(!db::balance::enabled(&c).unwrap());
    let read = |page, code: &str, from| {
        query(
            &c,
            &Query {
                from,
                to: 202612,
                code: code.into(),
                ..q(page)
            },
        )
        .unwrap()
    };
    for p in [202613, 202615] {
        if p != 202613 {
            c.execute_batch(
                "UPDATE entries SET p=202615,rawp='202615' WHERE p=202613;
                UPDATE flows SET p=202615,rawp='202615' WHERE p=202613",
            )
            .unwrap();
        }
        let t = read("余额", "", 202611);
        let v = t.info();
        let ids = read("明细", "1002", 202611).ids;
        assert_eq!(
            (
                ids.iter().map(|x| x.1).collect::<Vec<_>>(),
                &v["fullTotals"]["movementBalanced"]
            ),
            (vec![Some(1100000), None], &serde_json::Value::Null)
        );
        assert_eq!(t.rows.iter().find(|r| r[0] == "1002").unwrap()[6], "15.00");
        assert!(t.note.contains("发生额资料不全"));
        assert_eq!(v["fullTotals"]["complete"], false);
        assert!(v["filteredTotals"]["movementBalanced"].is_null());
        assert!(read("余额", "", 202612).info()["fullTotals"]["movementBalanced"].is_null());
    }
}

fn 两个年度未列分户() -> Connection {
    let c = 分户红冲();
    // 丙和丁可分别期初借、贷 100 元，全年各自借贷归零也无法区分。
    c.execute_batch("INSERT INTO entries(k,p,rawp,day,word,no,v,code,name,memo,dr,dims,main,party,qty,unit,price,fx,src,line,extra)
        SELECT k,p,rawp,day,word,no,v,code,name,memo,-dr,'客户:丁','丁','丁',qty,unit,price,fx,src,line+10,extra
        FROM entries WHERE v IN ('v5','v6');
        INSERT OR REPLACE INTO flows SELECT * FROM monthly WHERE code='1122'").unwrap();
    db::audit::refresh_where(&c, "1").unwrap();
    c
}

#[test]
fn 两个未列分户期初可正负抵消不可推零或跳过重分类() {
    let mut c = 两个年度未列分户();
    for to in [202612, 202606] {
        let t = query(
            &c,
            &Query {
                from: 202601,
                to,
                code: "1122".into(),
                ..q("辅助余额")
            },
        )
        .unwrap();
        for ds in ["客户:丙", "客户:丁"] {
            let row = t.rows.iter().find(|r| r[3] == ds).unwrap();
            assert!(
                row[5].is_empty() && row[9].is_empty() && row[13].contains("缺少"),
                "{row:?}"
            );
        }
        let r = reports::run(&mut c, &json!({"from":202601,"to":to,"reclass":true})).unwrap();
        assert_eq!(r["reliability"]["1122"]["reclass"], "缺依据");
    }
}

#[test]
fn 丁另有一月分户表不能把丙当作年度唯一未列户() {
    核对丁另有一月分户表(&mut 两个年度未列分户());
}

#[test]
fn 丁仅有一月分户表且全年无分录仍须计入年度未列户() {
    let mut c = 分户红冲();
    核对丁另有一月分户表(&mut c);
    // 把丁的独立表移到七月，六月查询仍须按全年数户，但不能提前列出七月余额。
    c.execute_batch(
        "UPDATE entries SET p=202607,rawp='202607',firstp=202607 WHERE k='H' AND dims='客户:丁'",
    )
    .unwrap();
    db::audit::refresh_where(&c, "1").unwrap();
    let t = query(
        &c,
        &Query {
            from: 202601,
            to: 202606,
            code: "1122".into(),
            ..q("辅助余额")
        },
    )
    .unwrap();
    let 丙 = t.rows.iter().find(|r| r[3] == "客户:丙").unwrap();
    assert!(丙[5].is_empty() && 丙[9].is_empty(), "{丙:?}");
    assert!(!t.rows.iter().any(|r| r[3] == "客户:丁"));
}

fn 核对丁另有一月分户表(c: &mut Connection) {
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price)
        SELECT k,202601,'202601',202601,0,code,name,'客户:丁',-1000000,0,0,-1000000,src,line+10,qty,unit,price
        FROM entries WHERE k='H' AND code='1122'").unwrap();
    db::audit::refresh_where(c, "1").unwrap();
    let t = query(
        c,
        &Query {
            from: 202601,
            to: 202612,
            code: "1122".into(),
            ..q("辅助余额")
        },
    )
    .unwrap();
    let row = |ds| t.rows.iter().find(|r| r[3] == ds).unwrap();
    assert_eq!(row("客户:乙")[5], "5.00");
    assert_eq!(&row("客户:丁")[4..6], ["贷", "100.00"]);
    assert_eq!((&row("客户:丙")[5][..], &row("客户:丙")[9][..]), ("", ""));
    let r = reports::run(c, &json!({"from":202601,"to":202612,"reclass":true})).unwrap();
    assert_eq!(r["reliability"]["1122"]["reclass"], "缺依据");
}

fn 二月独立分户账() -> Connection {
    let mut c = fresh();
    let mut j = String::from(
        "日期,凭证号,科目编码,科目名称,借方,贷方,客户
20260101,1,1122,应收账款,5,0,甲
20260101,1,6001,主营业务收入,0,5,
20260201,2,1122,应收账款,20,0,丙
20260201,2,6001,主营业务收入,0,20,
20260202,3,1122,应收账款,-20,0,丙
20260202,3,6001,主营业务收入,0,-20,",
    );
    for m in 3..=12 {
        j.push_str(&format!(
            "\n2026{m:02}01,1,1002,银行存款,1,0,\n2026{m:02}01,1,6001,主营业务收入,0,1,"
        ));
    }
    save(
        &mut c,
        vec![
            sheet("序时账", &j),
            sheet(
                "余额",
                "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额
202602,1122,应收账款,90,0,0,90",
            ),
        ],
    );
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price) VALUES
        ('H',202602,'202602',202602,0,'1122','应收账款','客户:甲',1000000,0,0,1000000,1,1,'','',''),
        ('H',202602,'202602',202602,0,'1122','应收账款','客户:乙',-100000,0,0,-100000,1,2,'','','')").unwrap();
    c
}

fn 二月乙重分类(c: &mut Connection) -> serde_json::Value {
    db::audit::refresh_where(c, "1").unwrap();
    let r = reports::run(c, &json!({"from":202602,"to":202602,"reclass":true})).unwrap();
    let item = r["detail"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["point"] == 202602 && v["code"] == "1122" && v["object"] == "客户:乙")
        .unwrap_or_else(|| panic!("{}", r["detail"]));
    json!([
        r["reliability"]["1122"]["reclass"],
        item["amount"],
        item["include"],
        item["pending"]
    ])
}

#[test]
fn 二月独立分户核平不混用一月发生或其他科目年表() {
    let mut c = 二月独立分户账();
    let mut results = Vec::new();
    for extra in [false, true] {
        if extra {
            c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price)
                SELECT k,202612,'202612',202601,0,'4001','实收资本',dims,0,0,0,0,src,line+10,qty,unit,price
                FROM entries WHERE k IN ('B','H')").unwrap();
        }
        results.push(二月乙重分类(&mut c));
    }
    let expected = json!(["有效数值", "10.00", true, false]);
    assert_eq!(results, [expected.clone(), expected]);
}

fn 二月独立分户账含年表() -> Connection {
    let c = 二月独立分户账();
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price) VALUES
        ('H',202612,'202612',202601,0,'1122','应收账款','客户:甲',950000,50000,0,1000000,1,3,'','',''),
        ('H',202612,'202612',202601,0,'1122','应收账款','客户:乙',-100000,0,0,-100000,1,4,'','','')").unwrap();
    c
}

fn 加入差一元的年度主账(c: &Connection) {
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,opening,dr,cr,closing,src,line,qty,unit,price)
        VALUES ('B',202612,'202612',202601,0,'1122','应收账款',860000,50000,0,910000,1,5,'','','')").unwrap();
}

#[test]
fn 同科目只有年度分户表时二月核平仅用于当月重分类() {
    let mut c = 二月独立分户账含年表();
    assert_eq!(
        二月乙重分类(&mut c),
        json!(["有效数值", "10.00", true, false])
    );
    let t = query(
        &c,
        &Query {
            from: 202601,
            to: 202602,
            code: "1122".into(),
            ..q("辅助余额")
        },
    )
    .unwrap();
    let 丙 = t.rows.iter().find(|r| r[3] == "客户:丙").unwrap();
    assert!(丙[5].is_empty() && 丙[9].is_empty(), "{丙:?}");

    // 年度主账与分户确有差额时，月表不能掩盖冲突。
    加入差一元的年度主账(&c);
    assert_eq!(二月乙重分类(&mut c)[0], "缺依据");
}

#[test]
fn 年度主辅差额不能因缺十一月序时账被二月核平解除() {
    let mut c = 二月独立分户账含年表();
    加入差一元的年度主账(&c);
    c.execute_batch(
        "DELETE FROM entries WHERE k='J' AND p=202611; DELETE FROM flows WHERE p=202611",
    )
    .unwrap();
    assert_eq!(
        二月乙重分类(&mut c),
        json!(["缺依据", "10.00", false, true])
    );
}

#[test]
fn 年度主辅差额不能因乙缺发生额被二月核平解除() {
    let mut c = 二月独立分户账含年表();
    加入差一元的年度主账(&c);
    c.execute_batch(
        "UPDATE entries SET dr=NULL,cr=NULL WHERE k='H' AND p=202612 AND dims='客户:乙'",
    )
    .unwrap();
    assert_eq!(
        二月乙重分类(&mut c),
        json!(["缺依据", "10.00", false, true])
    );
}

#[test]
fn 唯一红冲分户及主账滚算保留核平依据() {
    let c = 分户红冲();
    for (page, code) in [("辅助余额", "1122"), ("余额", "6601.09")] {
        let t = query(
            &c,
            &Query {
                from: 202606,
                to: 202606,
                code: code.into(),
                ..q(page)
            },
        )
        .unwrap();
        let source = &t
            .rows
            .iter()
            .find(|r| r[0] == code && (page == "余额" || r[3] == "客户:丙"))
            .unwrap()[13];
        assert!(
            source.contains("红冲归零")
                && source.contains("四项核平")
                && source.contains("202601")
                && source.contains("202606"),
            "{source}"
        );
    }
}

#[test]
fn 无关科目十二月累计不得放行九月控制未核实的科目和分户() {
    let mut c = fresh();
    let mut j = String::from("日期,凭证号,科目编码,科目名称,借方,贷方,客户");
    for m in 1..=6 {
        let (code, name, n) = if m == 1 {
            ("1122", "应收账款", 80)
        } else {
            ("1002", "银行存款", 1)
        };
        j.push_str(&format!(
            "\n20260{m}01,1,{code},{name},{n},0,甲\n20260{m}01,1,6001,主营业务收入,0,{n},"
        ));
    }
    save(
        &mut c,
        vec![
            sheet("序时账", &j),
            sheet(
                "余额",
                "期间,科目编码,科目名称,年初余额,累计借方,累计贷方,期末余额
202609,1122,应收账款,0,100,0,100",
            ),
        ],
    );
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price)
        SELECT 'H',p,rawp,firstp,cover,code,name,'客户:甲',opening,dr,cr,closing,src,line,qty,unit,price FROM entries WHERE k='B'").unwrap();
    let amount = |page| {
        query(
            &c,
            &Query {
                from: 202606,
                to: 202606,
                ..q(page)
            },
        )
        .unwrap()
        .rows
        .into_iter()
        .find(|r| r[0] == "1122")
        .unwrap()[6]
            .clone()
    };
    for extra in [false, true] {
        if extra {
            c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price)
                SELECT k,202612,'202612',firstp,cover,'4001','实收资本',dims,0,0,0,0,src,line+1,qty,unit,price FROM entries WHERE k IN ('B','H')").unwrap();
        }
        assert_eq!([amount("余额"), amount("辅助余额")], ["", ""]);
    }
}

#[test]
fn 同码跨月改变用途只按利润表营业收入归属客户() {
    let mut c = fresh();
    save(
        &mut c,
        vec![
            sheet(
                "余额",
                "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额
202601,6999,营业外收入,0,0,20,-20
202602,6999,主营业务收入,-20,0,100,-120
202602,9999,其他待核项目,0,1,1,0",
            ),
            sheet(
                "序时账",
                "日期,凭证号,科目编码,科目名称,借方,贷方,客户
20260101,1,6999,营业外收入,0,20,甲
20260101,1,1002,银行存款,20,0,
20260201,1,6999,主营业务收入,0,100,乙
20260201,1,1002,银行存款,100,0,",
            ),
        ],
    );
    let a = json!({"kind":7,"rank":"销售收入","rankMode":"per_year","from":202601,"to":202602});
    let r = reports::run(&mut c, &a).unwrap();
    assert_eq!(r["incomePending"], true);
    assert!(r["income"]
        .as_array()
        .unwrap()
        .iter()
        .any(|x| x[0] == "营业收入" && x[1] == "100.00"));
    let s = analysis::Suite::build(&mut c, &a).unwrap();
    let rank = s.options["rankings"].as_array().unwrap().last().unwrap();
    assert_eq!(rank["rows"][0][1][1], 1.0, "{rank}");
    assert_eq!(rank["rows"][0][0][1], 100.0);
    assert_eq!(rank["names"].as_array().unwrap().len(), 1);
    assert!(rank["names"][0].as_str().unwrap().contains("乙"));
}

#[test]
fn 分户目录与可筛对象双向一致且不拆给历史项目() {
    let mut s = workspace::Session::default();
    let c = 年账();
    c.execute_batch(
        "UPDATE entries SET dims='客户:甲；项目编号:X' WHERE k='J' AND p=202602 AND code='6001'",
    )
    .unwrap();
    s.db = Some(c);
    for (dim, items) in [("客户", json!(["甲"])), ("项目编号", json!(["X"]))] {
        let mut a = json!({"page":"辅助余额","from":202606,"to":202606,"code":"6001"});
        let dir = s
            .act(
                "auxDirectory",
                json!({"q":a,"dim":dim}),
                &workspace::Desk::default(),
            )
            .unwrap();
        assert_eq!(dir["items"], items);
        for value in dir["items"].as_array().unwrap() {
            a["dimFilters"] = json!([[dim, value]]);
            let t = query(
                s.db.as_ref().unwrap(),
                &serde_json::from_value(a.clone()).unwrap(),
            )
            .unwrap();
            assert_eq!(t.rows.len(), 1, "{a}");
            if dim == "项目编号" {
                assert!(
                    t.rows[0][5].is_empty()
                        && t.rows[0][9].is_empty()
                        && t.note.contains("余额依据")
                );
            } else {
                assert_eq!(t.rows[0][9], "60.00");
            }
        }
    }
}

#[test]
fn 金融民非农村集体不按企业编码强制映射利息股利() {
    for v in [
        "银行·新准则",
        "银行·旧准则",
        "保险·新准则",
        "保险·旧准则",
        "证券·新准则",
        "证券·旧准则",
        "民非·原制度",
        "民非·2026新制度",
        "农村集体经济组织",
    ] {
        let mut c = fresh();
        let y = if v == "民非·原制度" { 2025 } else { 2026 };
        save(
            &mut c,
            vec![sheet(
                "余额",
                &format!(
                    "期间,科目编码,科目名称,年初余额,累计借方,累计贷方,期末余额
{y}12,2231,应付利息,0,0,1,-1
{y}12,2232,应付股利,0,0,2,-2"
                ),
            )],
        );
        db::put(&c, &format!("制度:{y}"), v).unwrap();
        let r = reports::run(&mut c, &json!({"from":y*100+1,"to":y*100+12})).unwrap();
        for code in ["2231", "2232"] {
            assert!(
                r["accounts"][code]["item"].is_null(),
                "{v} {}",
                r["accounts"][code]
            );
            assert!(
                r["pending"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|x| x["code"] == code),
                "{v} {code}"
            );
        }
    }
}

#[test]
fn 真实借贷不平和父子差额分别告警() {
    let c = 年账();
    let totals = || {
        query(
            &c,
            &Query {
                from: 202601,
                to: 202612,
                ..q("余额")
            },
        )
        .unwrap()
        .info()["fullTotals"]
            .clone()
    };
    c.execute_batch("UPDATE entries SET opening=opening+10000,closing=closing+10000 WHERE k='B' AND code='1122'").unwrap();
    let t = totals();
    assert_eq!(t["balanceReason"], "末级科目借贷不平");
    assert_eq!(t["openingBalanced"], false);
    assert_eq!(t["movementBalanced"], true);
    assert_eq!(t["closingBalanced"], false);
    c.execute_batch(
        "UPDATE entries SET dr=dr+20000,closing=closing+20000 WHERE k='B' AND code='1002'",
    )
    .unwrap();
    let t = totals();
    assert_eq!(t["balanceReason"], "上下级科目金额不一致");
    assert_eq!(t["movementBalanced"], false);
    assert_eq!(t["parentChildDiff"][0]["code"], "1002");
    assert_eq!(t["parentChildDiff"][0]["dr"], "2.00");
}

fn 整棵红冲(月: i64, 情形: &str) -> Connection {
    let mut c = fresh();
    let 单月 = 月 == 10;
    let mut j = String::from("期间,日期,凭证号,科目编码,科目名称,借方,贷方");
    for m in (if 单月 { 月 } else { 1 })..=月 {
        if 情形 == "缺月" && m == 3 {
            continue;
        }
        j.push_str(&format!("\n2026{m:02},2026{m:02}01,1,1002,银行存款,1,0\n2026{m:02},2026{m:02}01,1,6001,主营业务收入,0,1"));
    }
    for (m, v, n) in [
        (if 单月 { 10 } else { 9 }, 2, "595.95"),
        (
            10,
            3,
            if 情形 == "差一分" {
                "-595.94"
            } else {
                "-595.95"
            },
        ),
    ] {
        j.push_str(&format!("\n2026{m:02},2026{m:02}02,{v},1473.02.01,合同资产_外部_经营应收账款,{n},0\n2026{m:02},2026{m:02}02,{v},1002,银行存款,0,{n}"));
    }
    if 情形 == "未覆盖调整" {
        j.push_str("\n2026-AA,20261231,4,1473.02.01,合同资产_外部_经营应收账款,1,0\n2026-AA,20261231,4,1002,银行存款,0,1");
    }
    if 情形.is_empty() && 月 == 11 {
        j.push_str(
            "
202609,20260903,5,1406,发出商品,25,0
202609,20260903,5,1002,银行存款,0,25
202610,20261003,6,1406,发出商品,-25,0
202610,20261003,6,1002,银行存款,0,-25",
        );
    }
    let n = if 单月 { 1 } else { 月 };
    let fields = if 单月 {
        "期初余额,借方发生额,贷方发生额"
    } else {
        "年初余额,累计借方,累计贷方"
    };
    let opening = if 情形 == "期初不平" {
        "1"
    } else if 情形 == "不完整" {
        ""
    } else {
        "0"
    };
    let closing = n + i64::from(情形 == "期末不平");
    let dr = n + i64::from(情形 == "发生不平");
    let b = format!("期间,科目编码,科目名称,{fields},期末余额\n2026{月},1002,银行存款,{opening},{dr},0,{closing}\n2026{月},6001,主营业务收入,0,0,{n},-{n}");
    save(&mut c, vec![sheet("序时账", &j), sheet("余额不含调整", &b)]);
    c
}

#[test]
fn 整棵未列红冲在累计全年和单月均核平() {
    for 月 in [11, 12, 10] {
        let c = 整棵红冲(月, "");
        let from = if 月 == 10 { 202610 } else { 202601 };
        let to = 202600 + 月;
        let t = query(
            &c,
            &Query {
                from,
                to,
                level: 99,
                ..q("余额")
            },
        )
        .unwrap();
        for code in ["1473", "1473.02", "1473.02.01"]
            .into_iter()
            .chain((月 == 11).then_some("1406"))
        {
            let r = t.rows.iter().find(|r| r[0] == code).unwrap();
            assert_eq!((&r[5][..], &r[9][..]), ("0.00", "0.00"), "{月} {r:?}");
            assert!(r[13].contains("原表未列·红冲归零"), "{r:?}");
        }
        let totals = &t.info()["fullTotals"];
        for k in ["openingBalanced", "movementBalanced", "closingBalanced"] {
            assert_eq!(totals[k], true, "{totals}");
        }
        assert_eq!(totals["parentChildUnchecked"], json!([]));
        let detail = query(
            &c,
            &Query {
                from,
                to,
                code: "1473.02.01".into(),
                ..q("明细")
            },
        )
        .unwrap();
        assert_eq!(detail.ids.first().unwrap().1, Some(5959500));
        assert_eq!(detail.ids.last().unwrap().1, Some(0));
        assert_eq!(
            scalar(
                &c,
                "SELECT count(*) FROM issues WHERE item='红冲归零' AND code='1473.02.01'"
            ),
            1
        );
    }
}

#[test]
fn 旧账重开复核未列分支且按原始月续算红冲() {
    let c = 整棵红冲(11, "旧账");
    let path = PathBuf::from(c.path().unwrap());
    c.execute_batch("DELETE FROM config WHERE key='按整棵未列科目复核红冲';
        DELETE FROM issues WHERE item='红冲归零';
        UPDATE issues SET status='待核实',result='未匹配',evidence=json_set(evidence,'$.balanceZero',0)
        WHERE item='账表发生核对' AND code='1473.02.01'").unwrap();
    drop(c);
    let c = db::open(&path).unwrap();
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM issues WHERE item='红冲归零'"),
        1
    );
    for (m, bal) in [("202609", 5959500), ("202610", 0)] {
        let detail = query(
            &c,
            &Query {
                raw_period: m.into(),
                code: "1473.02.01".into(),
                exact_code: true,
                ..q("明细")
            },
        )
        .unwrap();
        assert_eq!(
            detail.ids.last().unwrap().1,
            Some(bal),
            "{m} {}",
            detail.note
        );
    }
}

#[test]
fn 整棵未列红冲缺依据或差一分仍报警() {
    for 情形 in [
        "期初不平",
        "期末不平",
        "发生不平",
        "不完整",
        "缺月",
        "未覆盖调整",
        "差一分",
        "原表丢失",
        "来源冲突",
        "跨表年初冲突",
        "一级另有余额",
    ] {
        let c = 整棵红冲(12, 情形);
        if 情形 == "原表丢失" {
            c.execute_batch(
                "UPDATE sources SET raw=NULL WHERE id IN(SELECT src FROM entries WHERE k='B')",
            )
            .unwrap();
        }
        if 情形 == "一级另有余额" {
            c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,opening,dr,cr,closing,src,line,qty,unit,price)
                SELECT k,202601,'202601',202601,0,'1473','合同资产',10000,0,0,10000,src,line,'','',''
                FROM entries WHERE k='B' AND code='1002'").unwrap();
        }
        if 情形 == "跨表年初冲突" {
            c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,opening,dr,cr,closing,src,line,qty,unit,price)
                SELECT k,202601,'202601',202601,0,code,name,10000,10000,0,20000,src,line,'','',''
                FROM entries WHERE k='B' AND code='1002'").unwrap();
        }
        if 情形 == "来源冲突" {
            c.execute_batch("UPDATE entries SET cover=-1 WHERE k='B' AND code='1002'")
                .unwrap();
        }
        db::audit::refresh_where(&c, "1").unwrap();
        assert_eq!(
            scalar(&c, "SELECT count(*) FROM issues WHERE item='红冲归零'"),
            0,
            "{情形}"
        );
        let t = query(
            &c,
            &Query {
                from: 202601,
                to: 202612,
                level: 99,
                ..q("余额")
            },
        )
        .unwrap();
        let r = t.rows.iter().find(|r| r[0] == "1473.02.01").unwrap();
        assert!(r[5].is_empty() && r[9].is_empty(), "{情形} {r:?}");
        assert!(
            t.info()["fullTotals"]["openingBalanced"].is_null(),
            "{情形}"
        );
    }
}

#[test]
fn 明确备抵归属仅限本制度且笼统坏账仍待核() {
    let cases = [
        ("无形资产累计摊销", "无形资产"),
        ("固定资产累计折旧", "固定资产"),
        ("投资性房地产累计折旧", "投资性房地产"),
        ("投资性房地产累计摊销", "投资性房地产"),
        ("投资性房地产减值准备", "投资性房地产"),
        ("长期股权投资减值准备", "长期股权投资"),
        ("在建工程减值准备", "在建工程"),
        ("商誉减值准备", "商誉"),
        ("商品进销差价", "存货"),
        ("材料成本差异", "存货"),
        ("工程物资减值准备", "工程物资"),
        ("生产性生物资产累计折旧", "生产性生物资产"),
        ("生产性生物资产减值准备", "生产性生物资产"),
        ("债权投资减值准备", "债权投资"),
        ("持有至到期投资减值准备", "持有至到期投资"),
        ("可供出售金融资产减值准备", "可供出售金融资产"),
        ("坏账准备_应收款坏账准备", ""),
    ];
    let rows = cases
        .iter()
        .enumerate()
        .map(|(i, (name, _))| format!("202601,{},{name},-1,0,0,-1", 1900 + i))
        .collect::<Vec<_>>()
        .join("\n");
    for v in ["一般企业·新准则", "一般企业·旧准则"] {
        let r = 映射报表(v, &rows, 202601);
        for (i, (name, item)) in cases.iter().enumerate() {
            let code = (1900 + i).to_string();
            let available = !r["catalog"][item].is_null();
            assert_eq!(
                r["pending"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|p| p["code"] == code),
                !available,
                "{v} {name}"
            );
            if available {
                assert_eq!(r["accounts"][&code]["item"], *item, "{name}");
            }
        }
    }
}

#[test]
fn 快速归属保存校验修订号末级和方向并兼容原预览() {
    let mut c = 年账();
    let mut a =
        json!({"year":2026,"version":"一般企业·新准则","patch":{"1002.01":"存货"},"fast":true});
    let preview = reports::preview_mapping_change(&mut c, &a).unwrap();
    assert!(preview["changes"].is_array() && preview.get("profitDelta").is_some());
    a["baseRev"] = preview["baseRev"].clone();
    for bad in [
        json!({"1002":"存货"}),
        json!({"9999":"存货"}),
        json!({"1002.01":{"item":"存货","side":0,"kind":"资产","show":1,"add":1}}),
    ] {
        let mut b = a.clone();
        b["patch"] = bad;
        assert!(reports::patch_mapping(&mut c, &b).is_err());
    }
    let start = Instant::now();
    let saved = reports::patch_mapping(&mut c, &a).unwrap();
    eprintln!("快速保存耗时 {:?}", start.elapsed());
    assert_ne!(saved["baseRev"], a["baseRev"]);
    assert_eq!(
        saved,
        json!({"year":2026,"version":a["version"],"baseRev":saved["baseRev"]})
    );
    assert!(reports::patch_mapping(&mut c, &a)
        .unwrap_err()
        .to_string()
        .contains("映射已变化"));
    let report = reports::run(
        &mut c,
        &json!({"version":a["version"],"from":202601,"to":202612,"readOnly":true}),
    )
    .unwrap();
    assert_eq!(report["accounts"]["1002.01"]["item"], "存货");
    let slow = json!({"year":2026,"version":a["version"],"baseRev":saved["baseRev"],"patch":{"1002.01":"恢复默认"}});
    let old = reports::patch_mapping(&mut c, &slow).unwrap();
    assert!(old["changes"].is_array() && old.get("profitDelta").is_some());
}

#[test]
fn 分析切表共用基础报表且修订后重新取数() {
    let mut s = workspace::Session::default();
    s.db = Some(年账());
    let desk = workspace::Desk::default();
    let a = json!({"tabId":"甲","from":202601,"to":202612,"kind":0});
    let first = s.act("finance", a.clone(), &desk).unwrap();
    let (base, suite) = s.cached_analysis().unwrap();
    for kind in [3, 4] {
        let mut b = a.clone();
        b["kind"] = json!(kind);
        s.act("finance", b, &desk).unwrap();
        assert!(Arc::ptr_eq(&base, &s.cached_analysis().unwrap().0));
    }
    let mut b = a.clone();
    b["tabId"] = json!("乙");
    let again = s.act("finance", b, &desk).unwrap();
    assert!(Arc::ptr_eq(&suite, &s.cached_analysis().unwrap().1));
    assert_ne!(first["ticket"], again["ticket"]);
    let i = again["names"]
        .as_array()
        .unwrap()
        .iter()
        .position(|x| x == "货币资金")
        .unwrap();
    let cell = &again["rows"][i][0];
    assert_eq!(cell[1], 220.0);
    let explain = json!({"tabId":"乙","ticket":again["ticket"],"index":cell[0]});
    assert!(
        !s.act("explain", explain.clone(), &desk).unwrap()["sources"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(analysis::excel::render(
        &suite.graph,
        &suite.sheets,
        &json!({"exportScope":"整表"}),
        |_| Ok(())
    )
    .unwrap()
    .starts_with(b"PK"));
    let mut refresh = a.clone();
    refresh["force"] = json!(true);
    s.act("finance", refresh, &desk).unwrap();
    let (updated, fresh) = s.cached_analysis().unwrap();
    assert!(!Arc::ptr_eq(&base, &updated) && !Arc::ptr_eq(&suite, &fresh));
    let report = s
        .act(
            "reports",
            json!({"from":202601,"to":202612,"readOnly":true}),
            &desk,
        )
        .unwrap();
    s.act("patchMapping",json!({"year":2026,"version":report["version"],"baseRev":report["baseRev"],"patch":{"1002.01":"存货"},"fast":true}),&desk).unwrap();
    assert!(s.cached_analysis().is_none());
    assert!(s.act("explain", explain, &desk).is_err());
    let changed = s.act("finance", a.clone(), &desk).unwrap();
    assert_ne!(changed["revision"], first["revision"]);
    let i = changed["names"]
        .as_array()
        .unwrap()
        .iter()
        .position(|x| x == "存货")
        .unwrap();
    assert_eq!(changed["rows"][i][0][1], 220.0);
    s.act("analysisPrefs", json!({"save":true,"alerts":true}), &desk)
        .unwrap();
    assert!(s.cached_analysis().is_none());
    assert_ne!(
        s.act("finance", a, &desk).unwrap()["revision"],
        changed["revision"]
    );
    s.act("close", json!({}), &desk).unwrap();
    assert!(s.cached_analysis().is_none());
}

#[test]
fn 分析保存_换会话仍能解释并跳过重算() {
    let mut s = workspace::Session::default();
    s.db = Some(年账());
    let desk = workspace::Desk::default();
    let a = json!({"tabId":"甲","from":202601,"to":202612,"kind":0});
    let first = s.act("finance", a.clone(), &desk).unwrap();
    let m = json!({"from":202601,"to":202602,"mode":"continuous","code":"1002"});
    let month = s.act("months", m.clone(), &desk).unwrap();
    let mut next = workspace::Session::default();
    next.db = s.db.take();
    let restored = next.act("finance", a.clone(), &desk).unwrap();
    assert_eq!(restored["reuse"], "账套");
    assert_eq!(restored["rows"], first["rows"]);
    let i = restored["names"]
        .as_array()
        .unwrap()
        .iter()
        .position(|x| x == "货币资金")
        .unwrap();
    let info = next
        .act(
            "explain",
            json!({"tabId":"甲","ticket":restored["ticket"],"index":restored["rows"][i][0][0]}),
            &desk,
        )
        .unwrap();
    assert!(!info["sources"].as_array().unwrap().is_empty());
    let again = next.act("months", m, &desk).unwrap();
    assert_eq!(again["rows"], month["rows"]);
    assert_eq!(again["built"], 0);
    let changed = next
        .act(
            "months",
            json!({"from":202601,"to":202603,"mode":"continuous","code":"1002"}),
            &desk,
        )
        .unwrap();
    assert_eq!(changed["built"], 1);
}

#[test]
fn 班福_两侧合计红字零额及联查() {
    let c = 年账();
    c.execute_batch(
        "INSERT INTO entries(k,p,rawp,code,name,dr,cr,v) VALUES
    ('J',202801,'202801','1002.01','银行',-380,0,'a'),
    ('J',202801,'202801','1002.01','银行',100,200,'b'),
    ('J',202801,'202801','1002.01','银行',0,0,'c'),
    ('J',202801,'202801','1002.01','银行',NULL,400,'d'),
    ('A',202801,'202801','1002.01','银行',300,0,'a');",
    )
    .unwrap();
    let q=serde_json::from_value(json!({"page":"明细","code":"1002","from":202801,"to":202801,"leading":3,"runningBalance":false})).unwrap();
    let t = crate::db::query::query(&c, &q).unwrap();
    assert_eq!(t.len(), 2);
    let mut s = workspace::Session::default();
    s.db = Some(c);
    let desk = workspace::Desk::default();
    let x = s.act("benford", json!({}), &desk).unwrap();
    assert_eq!(
        x["counts"]["202801"]["1002.01"],
        json!([0, 0, 2, 1, 0, 0, 0, 0, 0])
    );
    assert_eq!(s.act("benford", json!({}), &desk).unwrap()["built"], 0);
}

#[test]
fn 分析保存_重导取消替换与损坏恢复() {
    let mut c = fresh();
    save(&mut c, vec![journal(202601, 10), journal(202602, 20)]);
    assert!(!c.table_exists(None, "analysis_results").unwrap());
    let count = |c: &Connection| db::saved::benford(c).unwrap()["built"].clone();
    assert_eq!(count(&c), 2);
    drop(preview(&mut c, vec![journal(202601, 30)]));
    assert_eq!(count(&c), 0);
    save(&mut c, vec![journal(202601, 10)]);
    assert_eq!(count(&c), 0);
    save(&mut c, vec![bal(202601, 10)]);
    assert_eq!(count(&c), 0);
    save(&mut c, vec![journal(202601, 30)]);
    assert_eq!(count(&c), 1);
    save(&mut c, vec![journal(202603, 40)]);
    assert_eq!(count(&c), 1);
    c.execute(
        "UPDATE analysis_results SET data=x'12' WHERE until=202601",
        [],
    )
    .unwrap();
    assert_eq!(count(&c), 1);
    let file = path("auditbook");
    db::pack(&c, &file).unwrap();
    let copy = db::open(&file).unwrap();
    assert_eq!(count(&copy), 0);
    c.execute_batch("CREATE TRIGGER 阻止结果保存 BEFORE INSERT ON analysis_results BEGIN SELECT RAISE(FAIL,'只读'); END;").unwrap();
    save(&mut c, vec![journal(202601, 80)]);
    let x = db::saved::benford(&c).unwrap();
    assert_eq!(x["saveNotice"], db::saved::NOTICE);
    assert_eq!(x["built"], 1);
    assert_ne!(x["counts"], db::saved::benford(&copy).unwrap()["counts"]);
}

#[test]
fn 分析保存_十六组之外及原账变更() {
    let mut s = workspace::Session::default();
    let job = workspace::Desk::default();
    s.db = Some(年账());
    let a = json!({"kind":0,"from":202601,"to":202612});
    let first = s.act("finance", a.clone(), &job).unwrap();
    for n in 0..17 {
        s.act(
            "finance",
            json!({"kind":3,"from":202501+n/12*100+n%12,"to":202501+n/12*100+n%12}),
            &job,
        )
        .unwrap();
    }
    assert_eq!(s.act("finance", a.clone(), &job).unwrap()["reuse"], "账套");
    let c = s.db.as_mut().unwrap();
    let file = path("auditbook");
    db::pack(c, &file).unwrap();
    let mut copy = workspace::Session::default();
    copy.db = Some(db::open(&file).unwrap());
    let x = copy.act("finance", a.clone(), &job).unwrap();
    assert_eq!(x["reuse"], "账套");
    assert_eq!(x["rows"], first["rows"]);
    let c = copy.db.as_mut().unwrap();
    db::put(c, "无余额表按零推算", "1").unwrap();
    let mut other = workspace::Session::default();
    other.db = copy.db.take();
    assert_eq!(other.act("finance", a, &job).unwrap()["reuse"], "新算");
}

#[test]
fn 分析保存_列数或比较期破损须单项重算() {
    let mut c = 年账();
    let a = json!({"from":202601,"to":202612,"kind":0});
    let mut suite = crate::analysis::Suite::build(&mut c, &a).unwrap();
    assert!(suite.valid());
    suite.periods[0].prior = Some(99);
    assert!(!suite.valid());
    suite.periods[0].prior = None;
    suite.sheets[0].rows[0].pop();
    assert!(!suite.valid());
}

#[test]
fn 分析保存_月度辅助口径与主账独立() {
    let c = 年账();
    let a = json!({"from":202601,"to":202602,"mode":"continuous","code":"6001"});
    let mut aux = a.clone();
    aux["aux"] = json!("客户:甲");
    aux["exactAux"] = json!(true);
    let rows = crate::monthly::read(&c, &a).unwrap();
    assert!(rows["rows"]
        .as_array()
        .unwrap()
        .iter()
        .all(|x| x[12] == "" && x[13].is_null()));
    crate::monthly::read(&c, &aux).unwrap();
    db::put(&c, "rule:6001", "客户").unwrap();
    assert_eq!(crate::monthly::read(&c, &a).unwrap()["built"], 0);
    assert_eq!(crate::monthly::read(&c, &aux).unwrap()["built"], 2);
    c.execute_batch("INSERT INTO entries(id,k,p,rawp,code,name,dr,cr,v) VALUES (100001,'J',202801,'202801','1002','银行',901,0,'a')").unwrap();
    let q = serde_json::from_value(
        json!({"page":"明细","leading":1,"sortKeys":[["dr",false]],"runningBalance":false}),
    )
    .unwrap();
    let detail = crate::db::query::query(&c, &q).unwrap();
    assert_eq!(detail.len(), 28);
}

#[test]
fn 分析保存_十表恢复导出及趋势防串账() {
    let mut c = 年账();
    let a = json!({"from":202601,"to":202612,"kind":0,"batch":true,"exportScope":"整表"});
    let suite = crate::analysis::Suite::build(&mut c, &a).unwrap();
    let basis = db::saved::basis(&c, true, true).unwrap();
    db::saved::write(&c, "合并导出", "测试", &basis, 202612, &suite).unwrap();
    let copy = db::saved::read::<crate::analysis::Suite>(&c, "合并导出", "测试", &basis).unwrap();
    assert!(copy.valid());
    assert_eq!(suite.data(), copy.data());
    let bytes = crate::analysis::excel::render(&copy.graph, &copy.sheets, &a, |_| Ok(())).unwrap();
    assert!(bytes.starts_with(b"PK"));
    let mut s = workspace::Session::default();
    let job = workspace::Desk::default();
    s.db = Some(c);
    let mut save = json!({"revision":0,"bookPath":"另一本账","basis":basis,"rows":[[202601,"6001",["10","","","0","0","0","10","0"]]]});
    assert!(s.act("saveTrends", save.clone(), &job).is_err());
    save["bookPath"] = json!("");
    s.act("saveTrends", save, &job).unwrap();
    let a = json!({"trend":true,"mode":"continuous","code":"6001","from":202601,"to":202602});
    let x = s.act("months", a.clone(), &job).unwrap();
    assert_eq!(x["trends"]["202601"]["6001"][0], "10");
    assert_eq!(x["trends"]["202602"]["6001"][0], "10");
    db::put(s.db.as_ref().unwrap(), "表样:测试:2026", "{}").unwrap();
    let x = s.act("months", a, &job).unwrap();
    assert_eq!(x["built"], 0);
    assert_eq!(x["trends"]["202601"]["6001"][1], "无法计算");
}

#[test]
fn 验收修复_混合编码与孤立科目按真实目录归集() {
    let mut c = fresh();
    save(&mut c, vec![
        sheet("余额","期间,科目编码,科目名称,科目级次,期初余额,借方,贷方,期末余额\n202501,1002,银行存款,1,0,10,0,10\n202501,10021,分行,2,0,10,0,10"),
        sheet("序时账","日期,凭证号,科目编码,科目名称,借方,贷方\n20250101,1,10021,分行,10,0\n20250101,1,660201,孤立,0,10")
    ]);
    let x = db::saved::benford(&c).unwrap();
    assert!(x["names"]["6602"].is_null());
    assert_eq!(x["names"]["1002"], "银行存款");
    assert_eq!(x["parents"]["10021"], "1002");
    for code in ["100201.01", "100201-01"] {
        assert!(db::balance::is_child_code("1002", code));
    }
    assert!(!db::balance::is_child_code("1002", "10021.01"));
}

#[test]
fn 验收修复_班福只取实际成员且保留直记() {
    let c = fresh();
    for code in [
        "1002",
        "10021",
        "1002001",
        "100200101",
        "100201.01",
        "100299",
    ] {
        c.execute(
            "INSERT INTO entries(k,p,rawp,code,name,dr,cr) VALUES('J',202501,'202501',?1,?1,100,0)",
            [code],
        )
        .unwrap();
    }
    let q = serde_json::from_value(
        json!({"page":"明细","code":"1002","from":202501,"to":202501,
        "codes":["1002","10021","1002001","100200101","100201.01"],"leading":1}),
    )
    .unwrap();
    assert_eq!(query(&c, &q).unwrap().len(), 5);
}

#[test]
fn 验收修复_补导新年度只更新动态比较() {
    let mut c = fresh();
    save(&mut c, vec![journal(202501, 10)]);
    let desk = workspace::Desk::default();
    let mut s = workspace::Session::default();
    s.db = Some(c);
    let all = json!({"kind":0,"mode":"多年度比较"});
    let fixed = json!({"kind":0,"mode":"多年度比较","last":2025});
    let first = s.act("finance", all.clone(), &desk).unwrap();
    s.act("finance", fixed.clone(), &desk).unwrap();
    let mut c = s.db.take().unwrap();
    save(&mut c, vec![journal(202601, 20)]);
    let mut next = workspace::Session::default();
    next.db = Some(c);
    assert_eq!(next.act("finance", fixed, &desk).unwrap()["reuse"], "账套");
    let now = next.act("finance", all, &desk).unwrap();
    assert_eq!(now["reuse"], "新算");
    assert_ne!(first["rows"][0], now["rows"][0]);
}

#[test]
fn 验收修复_客商归并使已存趋势失效() {
    let c = 年账();
    let old = db::saved::basis(&c, true, true).unwrap();
    db::saved::write(&c, "趋势", "202601:6001", &old, 202601, &json!(["10"])).unwrap();
    db::put(&c, "财务分析", r#"{"aliases":{"甲":"乙"}}"#).unwrap();
    let new = db::saved::basis(&c, true, true).unwrap();
    assert!(db::saved::read::<serde_json::Value>(&c, "趋势", "202601:6001", &new).is_none());
}

#[test]
fn 验收修复_十七页后首张财务分析仍能解释和导出() {
    let mut s = workspace::Session::default();
    s.db = Some(年账());
    let desk = workspace::Desk::default();
    let mut a = json!({"tabId":"首张","from":202601,"to":202612,"kind":0});
    let first = s.act("finance", a.clone(), &desk).unwrap();
    for n in 0..16 {
        let p = 202501 + n / 12 * 100 + n % 12;
        s.act(
            "finance",
            json!({"tabId":n.to_string(),"kind":3,"from":p,"to":p}),
            &desk,
        )
        .unwrap();
    }
    // 打开第十七张时先激活再装入结果，下一次切换才会执行淘汰。
    s.act(
        "finance",
        json!({"tabId":"15","kind":3,"from":202604,"to":202604}),
        &desk,
    )
    .unwrap();
    let i = first["names"]
        .as_array()
        .unwrap()
        .iter()
        .position(|x| x == "货币资金")
        .unwrap();
    a["ticket"] = first["ticket"].clone();
    a["revision"] = first["revision"].clone();
    a["index"] = first["rows"][i][0][0].clone();
    let info = s.act("explain", a.clone(), &desk).unwrap();
    assert!(!info["sources"].as_array().unwrap().is_empty());
    for n in 0..17 {
        s.act(
            "finance",
            json!({"tabId":n.to_string(),"from":202601,"to":202612,"kind":3}),
            &desk,
        )
        .unwrap();
    }
    a["finance"] = json!(true);
    a["jobId"] = json!("首张");
    a["exportScope"] = json!("整表");
    a["batch"] = json!(true);
    assert_eq!(s.finance_ticket(&a).unwrap(), first["ticket"]);
    a["ticket"] = json!(0);
    assert!(s.finance_ticket(&a).is_err());
    a["ticket"] = first["ticket"].clone();
    a["revision"] = json!(1);
    assert!(s.finance_ticket(&a).is_err());
    a["revision"] = first["revision"].clone();
    a["batch"] = json!(false);
    a["rects"] = json!([]);
    let restored = s.finance_for_tab(&a).unwrap();
    assert_eq!(restored.data()["rows"], first["rows"]);
    let bytes =
        crate::analysis::excel::render(&restored.graph, &restored.sheets, &a, |_| Ok(())).unwrap();
    use calamine::Reader;
    let mut book = calamine::Xlsx::new(std::io::Cursor::new(bytes)).unwrap();
    let rows = book.worksheet_range_at(0).unwrap().unwrap();
    assert!(rows.cells().any(|(_, _, v)| v.to_string() == "货币资金"));
    a["revision"] = json!(1);
    assert!(s.finance_for_tab(&a).is_err());
}

#[test]
fn 验收修复_趋势按月补算并复用() {
    let mut c = 年账();
    let a = json!({"from":202601,"to":202602,"trend":true,"mode":"continuous","code":"6001","reclass":true});
    let x = monthly::run(&mut c, &a).unwrap();
    assert_eq!(
        x["trends"]["202602"]["6001"],
        json!(["10", "无法计算", "0.00%", "0", "0", "0.00", "10.00", "0"])
    );
    let before = c.total_changes();
    assert_eq!(monthly::run(&mut c, &a).unwrap()["trends"], x["trends"]);
    assert_eq!(c.total_changes(), before);
    db::put(&c, "财务分析", r#"{"aliases":[]}"#).unwrap();
    monthly::run(&mut c, &a).unwrap();
    assert!(c.total_changes() > before);
}

#[test]
fn 验收修复_趋势保留大额尾数及上期零值() {
    let mut c = fresh();
    save(
        &mut c,
        vec![sheet(
            "余额",
            "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额
202501,6001,主营业务收入,0,0,0,0
202502,6001,主营业务收入,0,0,900000000000000.05,-900000000000000.05",
        ),sheet("序时账","日期,凭证号,科目编码,科目名称,借方,贷方
20250101,1,6001,主营业务收入,0,1
20250102,2,6001,主营业务收入,0,-1
20250201,3,6001,主营业务收入,0,900000000000000.05")],
    );
    let a = json!({"from":202501,"to":202502,"trend":true,"mode":"continuous","code":"6001"});
    let x = monthly::run(&mut c, &a).unwrap();
    let row = &x["trends"]["202502"]["6001"];
    assert_eq!(row[0], "900000000000000.05");
    assert_eq!(row[2], "上期为零");
    assert_eq!(row[6], "900000000000000.05");
}

#[test]
fn 验收修复_待核结转不显示经营发生且保留凭证数() {
    let mut c = 年账();
    c.execute_batch(
        "INSERT OR REPLACE INTO closing(id,amt,why)
        SELECT id,0,'损益待核' FROM entries WHERE k='J' AND code='6001' AND p=202602",
    )
    .unwrap();
    let a = json!({"from":202602,"to":202602,"trend":true,"mode":"continuous","code":"6001"});
    let x = monthly::run(&mut c, &a).unwrap();
    let row = &x["trends"]["202602"]["6001"];
    assert_eq!(
        row,
        &json!(["", "无法计算", "无法计算", "0", "-10", "0.00", "10.00", "1"])
    );
}

#[test]
fn 验收修复_班福切换首位数沿用完整逐笔余额() {
    let mut c = fresh();
    save(&mut c, vec![
        sheet("余额","期间,科目编码,科目名称,年初余额,累计借方,累计贷方,期末余额\n202601,1002,银行存款,100,28,0,128"),
        sheet("序时账","日期,凭证号,科目编码,科目名称,借方,贷方\n20260101,1,1002,银行存款,8,0\n20260102,2,1002,银行存款,20,0")
    ]);
    let detail = |digit| {
        let q = serde_json::from_value(json!({"page":"明细","from":202601,"to":202601,
            "code":"1002","codes":["1002"],"leading":digit,"runningBalance":true}))
        .unwrap();
        query(&c, &q)
            .unwrap()
            .ids
            .into_iter()
            .map(|x| x.1)
            .collect::<Vec<_>>()
    };
    assert_eq!(detail(2), [Some(1280000)]);
    assert_eq!(detail(8), [Some(1080000)]);
    assert_eq!(detail(0), [Some(1080000), Some(1280000)]);
}

#[test]
fn 验收修复_旧账套已存动态结果补导后不漏新年() {
    let mut c = fresh();
    save(&mut c, vec![journal(202501, 10)]);
    let a = json!({"kind":0,"mode":"多年度比较"});
    let old = crate::analysis::Suite::build(&mut c, &a).unwrap();
    let basis = db::saved::basis(&c, true, true).unwrap();
    db::saved::write(&c, "财务", &a.to_string(), &basis, 202501, &old).unwrap();
    save(&mut c, vec![journal(202601, 20)]);
    let mut s = workspace::Session::default();
    s.db = Some(c);
    let x = s.act("finance", a, &workspace::Desk::default()).unwrap();
    assert!(x["periods"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["to"] == 202601));
}

#[test]
fn 验收修复_单月趋势不指定比较模式也返回八列() {
    let mut c = 年账();
    let x = monthly::run(
        &mut c,
        &json!({"from":202601,"to":202601,"trend":true,
        "code":"6001","runningBalance":false}),
    )
    .unwrap();
    assert_eq!(
        x["trends"]["202601"]["6001"],
        json!(["10", "无法计算", "无法计算", "0", "0", "0.00", "10.00", "0"])
    );
}
