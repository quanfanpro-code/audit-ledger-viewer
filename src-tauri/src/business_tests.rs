use super::*;
use serde_json::json;
#[test]
fn 公式导出引用缓存和缺数() {
    let mut c = book(&[
        ("001", "银行存款", 0, 100, 0),
        ("601", "主营业务收入", 0, 0, 100),
    ]);
    let a = json!({"from":202601,"to":202601,"settings":{"forms":{"公式甲":"(营业收入+[科目:601])/2","甲除零":"营业收入/0","缺数":"无此项目+1"}}});
    let x = reports::run(&mut c, &a).unwrap();
    assert_eq!(find(&x, "income", "甲除零")[1], "");
    assert_eq!(find(&x, "income", "缺数")[1], "");
    assert_eq!(find(&x, "income", "公式甲")[1], "100.00");
    let file = path("xlsx");
    fs::write(&file,reports::workbook(&json!({"headers":["项目","金额"],"rows":x["income"],"forms":x["settings"]["forms"],"inputs":x["inputs"]})).unwrap()).unwrap();
    let result = read(&file).unwrap();
    assert!(result[0]
        .rows
        .iter()
        .any(|r| r[0] == "公式甲" && r[1] == "100"));
    println!("公式工作簿 {}", file.display());
}
#[test]
fn 保险新旧银行证券和新列报() {
    for (v, name, expected) in [
        ("保险·新准则", "保险服务收入", "保险服务业绩"),
        ("保险·旧准则", "保费收入", "保费收入"),
        ("银行·新准则", "利息收入", "利息净收入"),
        ("证券·新准则", "手续费及佣金收入", "手续费及佣金净收入"),
        ("一般企业·2026列报", "主营业务收入", "经营利润"),
    ] {
        let mut c = book(&[
            ("001", "银行存款", 0, 100, 0),
            ("601", name, 0, 100, 100),
            ("411", "本年利润", 0, 0, 100),
        ]);
        post(&mut c,&format!("202601,2026-01-01,记,1,001,银行存款,收,100,\n202601,2026-01-01,记,1,601,{name},收,,100\n202601,2026-01-01,记,2,601,{name},结转,100,\n202601,2026-01-01,记,2,411,本年利润,结转,,100"));
        let x = report(&mut c, v);
        assert_eq!(find(&x, "income", expected)[1], "100.00", "{v}");
        assert_eq!(x["checks"][0][6], "0.00");
    }
}
#[test]
fn 民非部分结转及限制归属() {
    for n in [0, 10, 30] {
        let mut c = book(&[
            ("001", "银行存款", 0, 30, 0),
            ("301", "限定性净资产", 0, 0, n),
            ("302", "非限定性净资产", 0, 0, 0),
            ("501", "捐赠收入—限定性", 0, n, 30),
        ]);
        let transfer = if n > 0 {
            format!("\n202601,2026-01-01,记,2,501,捐赠收入—限定性,转,{n},\n202601,2026-01-01,记,2,301,限定性净资产,转,,{n}")
        } else {
            String::new()
        };
        post(&mut c,&format!("202601,2026-01-01,记,1,001,银行存款,收,30,\n202601,2026-01-01,记,1,501,捐赠收入—限定性,收,,30{transfer}"));
        let x = report(&mut c, "民非·2026新制度");
        assert_eq!(x["checks"][0][5], "30.00");
        assert_eq!(x["checks"][0][6], "0.00");
        assert_eq!(x["checks"][1][5], "0.00");
    }
}
#[test]
fn 非标准转入与禁止重复来源() {
    let mut c = book(&[
        ("001", "应交税费—待抵扣进项税额", 0, 10, 0),
        ("002", "其他流动资产", 0, 0, 0),
        ("003", "应付账款", 0, 0, 10),
    ]);
    let group =
        json!({"group":"税费转其他流动资产","source":"001","target":"002","dir":1,"on":true});
    let mut a = json!({"from":202601,"to":202601,"settings":{"enabled":true,"groups":[group]}});
    let x = reports::run(&mut c, &a).unwrap();
    assert_eq!(find(&x, "balance", "其他流动资产")[2], "10.00");
    assert_eq!(find(&x, "balance", "平衡差额")[2], "0.00");
    a["settings"]["groups"][0]["target"] = json!("@其他流动资产");
    let x = reports::run(&mut c, &a).unwrap();
    assert_eq!(x["detail"][0]["amount"], "10.00");
    a["settings"]["groups"][0]["on"] = json!(false);
    let x = reports::run(&mut c, &a).unwrap();
    assert_eq!(x["detail"], json!([]));
    assert_eq!(find(&x, "balance", "其他流动资产")[2], "0.00");
}
#[test]
fn 原凭证反查及年度边界() {
    let data: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/counterpart_golden/cases.json"
    ))
    .unwrap();
    let mut c = fresh();
    let mut s = vec![];
    for r in data["reverse_input"].as_array().unwrap() {
        let day = r["会计月"].as_str().unwrap();
        s.push(format!(
            "{},{day},记,{},{},{},{},{},{}",
            day[..7].replace("-", ""),
            r["凭证编号"].as_str().unwrap(),
            r["科目编号"].as_str().unwrap(),
            r["一级科目"].as_str().unwrap(),
            r["业务说明"].as_str().unwrap(),
            r["借方发生额"],
            r["贷方发生额"]
        ));
    }
    post(&mut c, &s.join("\n"));
    for row in sets(&c, "SELECT DISTINCT v FROM entries").unwrap() {
        let r = counterpart::lines(&c, &row[0]).unwrap();
        let edges = counterpart::jobs::reverse(&c, &r, 200).unwrap();
        for e in edges {
            for (i, j, v) in [(e.i, e.j, e.a), (e.j, e.i, e.b)] {
                let x = &r[i];
                let target = &data["reverse_output"][(x.id - 1) as usize];
                assert_eq!(target["对方科目"], r[j].name);
                assert_eq!(v, x.net());
                if x.memo.starts_with('[') {
                    assert_eq!(e.why, "原凭证冲销")
                }
            }
        }
        if r[0].day.contains("-07-") {
            let mut z = r.clone();
            for x in &mut z {
                x.day = "2027-01-01".into()
            }
            assert!(counterpart::jobs::reverse(&c, &z, 200)
                .unwrap()
                .iter()
                .any(|e| e.why.contains("待核")));
        }
    }
}
#[test]
fn 报表03_亏损与期初已重述() {
    let mut c = book(&[
        ("001", "银行存款", 100, 0, 30),
        ("410", "利润分配", -100, 0, 0),
        ("411", "本年利润", 0, 20, 0),
        ("601", "管理费用", 0, 30, 20),
    ]);
    post(&mut c,"202601,2026-01-01,记,1,411,本年利润,转,20,\n202601,2026-01-01,记,1,601,管理费用,转,,20\n202601,2026-01-01,记,2,601,管理费用,费用,30,\n202601,2026-01-01,记,2,001,银行存款,费用,,30");
    assert_eq!(
        report(&mut c, GEN)["checks"][0],
        json!([
            "未分配利润",
            "100.00",
            "-30.00",
            "0.00",
            "70.00",
            "70.00",
            "0.00"
        ])
    );
    let mut c = book(&[
        ("001", "银行存款", 50, 0, 20),
        ("410", "利润分配", -50, 20, 0),
    ]);
    post(&mut c,"202601,2026-01-01,记,1,410,利润分配,分配,20,\n202601,2026-01-01,记,1,001,银行存款,分配,,20");
    assert_eq!(report(&mut c, GEN)["checks"][0][4], "30.00");
}
#[test]
fn 报表04_人工拆分与后台进度() {
    let path = path("auditbook");
    let mut c = db::open(&path).unwrap();
    post(&mut c,"202601,2026-01-01,记,1,001,应收账款,销售,113,\n202601,2026-01-01,记,1,601,主营业务收入,销售,,100\n202601,2026-01-01,记,1,222,应交税费,销售,,13\n202601,2026-01-01,记,2,601,主营业务收入,结转,100,\n202601,2026-01-01,记,2,411,本年利润,结转,,100");
    let sample = super::path("auditbook");
    db::pack(&c, &sample).unwrap();
    println!("未拆分桌面样本 {}", sample.display());
    let before = report(&mut c, GEN);
    let job = counterpart::jobs::Job::default();
    job.start(path.clone(), String::new(), None);
    for _ in 0..100 {
        if job.status().starts_with("已完成") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(30))
    }
    assert_eq!(job.status(), "已完成 2 张");
    let a = json!({"from":202601,"to":202601,"code":"001"});
    let x = counterpart::jobs::list(&c, &a).unwrap();
    assert_eq!(x["debit"], "113.00");
    assert_eq!(x["total"], "2");
    let key = x["rows"][0][14].as_str().unwrap();
    assert!(counterpart::jobs::manual(&mut c, &json!({"key":key,"pairs":[[1,2,"115"]]})).is_err());
    counterpart::jobs::manual(&mut c, &json!({"key":key,"pairs":[[1,2,"100"],[1,3,"13"]]}))
        .unwrap();
    job.start(path, key.into(), None);
    for _ in 0..100 {
        if job.status().starts_with("已完成") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(30))
    }
    assert_eq!(job.status(), "已完成 1 张");
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM allocation WHERE manual=1"),
        2
    );
    assert_eq!(before, report(&mut c, GEN));
}
#[test]
fn 分析导出回读() {
    let data=reports::workbook(&json!({"note":"原账","headers":["编码","列示金额"],"rows":[["001","-10.0040"],["002","113.00"]]})).unwrap();
    let p = path("xlsx");
    fs::write(&p, data).unwrap();
    let r = read(&p).unwrap();
    assert_eq!(r[0].rows[2], ["001", "-10.004"]);
    assert_eq!(r[0].rows[3][1], "113");
}
#[test]
fn 报表05_普通客户与仅部门() {
    for names in ["甲,甲", "甲,乙"] {
        let mut c = book(&[
            ("001", "应收账款", 0, 100, 10),
            ("002", "银行存款", 0, 10, 100),
        ]);
        let mut s="期间,科目编码,科目名称,部门,期初余额,借方发生额,贷方发生额,期末余额\n202601,001,应收账款,一,0,100,0,100\n202601,001,应收账款,二,0,0,10,-10".to_owned();
        if names == "甲,甲" {
            s = s
                .replace("部门", "客户,部门")
                .replace("应收账款,", "应收账款,甲,")
        }
        save(&mut c, vec![sheet("辅助余额", &s)]);
        let mut x = report(&mut c, GEN);
        x["settings"]["enabled"] = json!(true);
        let x = reports::run(
            &mut c,
            &json!({"from":202601,"to":202601,"settings":x["settings"]}),
        )
        .unwrap();
        assert_eq!(x["detail"], json!([]));
        assert_eq!(find(&x, "balance", "应收账款")[2], "90.00");
    }
}
#[test]
fn 报表06_手工指定合同和目标科目() {
    let mut c = book(&[
        ("001", "应收账款", 0, 0, 113),
        ("002", "银行存款", 0, 113, 0),
        ("003", "预收账款", 0, 0, 0),
    ]);
    let mut x = report(&mut c, GEN);
    x["settings"]["enabled"] = json!(true);
    x["settings"]["groups"][0]["target"] = json!("@合同负债");
    let mut a = json!({"from":202601,"to":202601,"settings":x["settings"]});
    let x = reports::run(&mut c, &a).unwrap();
    assert_eq!(x["detail"][0]["pending"], true);
    a["edits"] = json!([{"id":x["detail"][0]["id"],"amount":"100","tax":"13","include":true}]);
    let x = reports::run(&mut c, &a).unwrap();
    assert_eq!(find(&x, "balance", "合同负债")[2], "100.00");
    a["edits"][0]["target"] = json!("003");
    let x = reports::run(&mut c, &a).unwrap();
    assert_eq!(find(&x, "balance", "预收账款")[2], "100.00");
    a["edits"][0]["target"] = json!("不存在");
    assert!(reports::run(&mut c, &a).is_err());
}
fn report(c: &mut Connection, v: &str) -> Value {
    reports::run(c, &json!({"from":202601,"to":202601,"version":v})).unwrap()
}
fn find<'a>(x: &'a Value, k: &str, n: &str) -> &'a Value {
    x[k].as_array()
        .unwrap()
        .iter()
        .find(|r| r[0] == n)
        .unwrap_or_else(|| panic!("缺 {n} {:?}", x[k]))
}
const GEN: &str = "一般企业·新准则";
#[test]
fn 报表原金额万元换算与四位整数() {
    // 以元为输入，覆盖乘一万后超过 32 位整数范围的情形。
    let mut c = book(&[
        ("001", "银行存款", 1000000, 300000, 0),
        ("310", "收益分配", -1000000, 0, 0),
        ("501", "经营收入", 0, 0, 300000),
    ]);
    let x = report(&mut c, "农村集体经济组织");
    assert_eq!(find(&x, "balance", "未分配收益")[2], "1300000.00");
    assert_eq!(find(&x, "income", "年末未分配收益")[1], "1300000.00");
    let mut c = book(&[
        ("001", "银行存款", 1000000, 900000, 200000),
        ("410", "利润分配", -1000000, 200000, 0),
        ("411", "本年利润", 0, 0, 600000),
        ("601", "主营业务收入", 0, 600000, 900000),
    ]);
    post(&mut c,"202601,2026-01-01,记,1,001,银行存款,收入,900000,\n202601,2026-01-01,记,1,601,主营业务收入,收入,,900000\n202601,2026-01-01,记,2,601,主营业务收入,结转,600000,\n202601,2026-01-01,记,2,411,本年利润,结转,,600000\n202601,2026-01-01,记,3,410,利润分配,分配,200000,\n202601,2026-01-01,记,3,001,银行存款,分配,,200000");
    let x = report(&mut c, GEN);
    assert_eq!(x["checks"][0][4], "1700000.00");
    assert_eq!(x["checks"][0][5], "1700000.00");
    let mut c = book(&[
        ("001", "银行存款", 0, 100000, 100000),
        ("660", "财务费用—利息收入", 0, 0, 100000),
        ("670", "信用减值损失", 0, 100000, 0),
    ]);
    let x = report(&mut c, GEN);
    assert_eq!(find(&x, "income", "信用减值损失")[1], "-100000.00");
    assert_eq!(find(&x, "income", "其中：利息收入")[1], "100000.00");
    let mut c = book(&[
        ("001", "银行存款", 500000, 0, 500000),
        ("611", "管理费用", 0, 500000, 0),
    ]);
    assert_eq!(
        find(&report(&mut c, "小企业会计准则"), "income", "净利润")[1],
        "-500000.00"
    );
    let mut c = book(&[
        ("001", "银行存款", 1300000, 50000, 0),
        ("301", "限定性净资产", -500000, 200000, 0),
        ("302", "非限定性净资产", -800000, 0, 250000),
        ("303", "以前年度净资产调整", 0, 50000, 50000),
    ]);
    post(&mut c,"202601,2026-01-01,记,1,301,限定性净资产,解除,200000,\n202601,2026-01-01,记,1,302,非限定性净资产,解除,,200000\n202601,2026-01-01,记,2,001,银行存款,调整,50000,\n202601,2026-01-01,记,2,303,以前年度净资产调整,调整,,50000\n202601,2026-01-01,记,3,303,以前年度净资产调整,调整,50000,\n202601,2026-01-01,记,3,302,非限定性净资产,调整,,50000");
    let x = report(&mut c, "民非·2026新制度");
    assert_eq!(x["checks"][0][4], "300000.00");
    assert_eq!(x["checks"][1][4], "1050000.00");
    let mut c = book(&[
        ("001", "应收账款", 0, 1000000, 1130000),
        ("002", "银行存款", 0, 130000, 0),
    ]);
    save(&mut c,vec![sheet("辅助余额","期间,科目编码,科目名称,客户,部门,合同编号,增值税,期初余额,借方发生额,贷方发生额,期末余额\n202601,001,应收账款,甲,东,A,0,0,1000000,0,1000000\n202601,001,应收账款,甲,西,B,130000,0,0,1130000,-1130000")]);
    let mut a = json!({"from":202601,"to":202601,"settings":report(&mut c,GEN)["settings"]});
    a["settings"]["enabled"] = json!(true);
    a["settings"]["groups"][0]["target"] = json!("@合同负债");
    let x = reports::run(&mut c, &a).unwrap();
    for (k, n) in [
        ("应收账款", "1000000.00"),
        ("合同负债", "1000000.00"),
        ("其他流动负债", "130000.00"),
    ] {
        assert_eq!(find(&x, "balance", k)[2], n)
    }
}
fn book(rows: &[(&str, &str, i64, i64, i64)]) -> Connection {
    let mut c = fresh();
    let mut s = "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额".to_string();
    for &(code, n, o, d, t) in rows {
        s += &format!("\n202601,{code},{n},{o},{d},{t},{}", o + d - t)
    }
    save(&mut c, vec![sheet("余额", &s)]);
    c
}
fn post(c: &mut Connection, s: &str) {
    save(
        c,
        vec![sheet(
            "序时账",
            &format!("期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额\n{s}"),
        )],
    );
}
#[test]
fn 报表01_农集未转部分转全转() {
    for n in [0, 10, 30] {
        let mut c = book(&[
            ("001", "银行存款", 100, 30, 0),
            ("310", "收益分配", -100, 0, 0),
            ("311", "本年收益", 0, 0, n),
            ("501", "经营收入", 0, n, 30),
        ]);
        if n > 0 {
            post(&mut c,&format!("202601,2026-01-01,记,1,501,经营收入,转,{n},\n202601,2026-01-01,记,1,311,本年收益,转,,{n}\n202601,2026-01-01,记,2,001,银行存款,收,30,\n202601,2026-01-01,记,2,501,经营收入,收,,30"))
        }
        let x = report(&mut c, "农村集体经济组织");
        assert_eq!(find(&x, "balance", "未分配收益")[2], "130.00");
        assert_eq!(find(&x, "income", "年末未分配收益")[1], "130.00");
        assert_eq!(x["checks"][0][6], "0.00");
    }
}
#[test]
fn 报表01_民非转换与以前年度调整() {
    let mut c = book(&[
        ("001", "银行存款", 130, 5, 0),
        ("301", "限定性净资产", -50, 20, 0),
        ("302", "非限定性净资产", -80, 0, 25),
        ("303", "以前年度净资产调整", 0, 5, 5),
    ]);
    post(&mut c,"202601,2026-01-01,记,1,301,限定性净资产,解除,20,\n202601,2026-01-01,记,1,302,非限定性净资产,解除,,20\n202601,2026-01-01,记,2,001,银行存款,调整,5,\n202601,2026-01-01,记,2,303,以前年度净资产调整,调整,,5\n202601,2026-01-01,记,3,303,以前年度净资产调整,调整,5,\n202601,2026-01-01,记,3,302,非限定性净资产,调整,,5");
    let x = report(&mut c, "民非·2026新制度");
    for (i, key, n, delta) in [
        (0, "限定性净资产", "30.00", "-20.00"),
        (1, "非限定性净资产", "105.00", "20.00"),
    ] {
        assert_eq!(x["checks"][i][4], n);
        assert_eq!(x["checks"][i][6], "0.00");
        assert_eq!(find(&x, "income", &format!("{key}·内部转换"))[1], delta);
    }
}
#[test]
fn 报表01_小企业差错以及制度隔离() {
    let mut c = book(&[
        ("001", "银行存款", 100, 0, 50),
        ("611", "管理费用", 0, 50, 0),
    ]);
    let x = report(&mut c, "小企业会计准则");
    assert_eq!(find(&x, "income", "净利润")[1], "-50.00");
    for v in reports::VERSIONS.as_object().unwrap().keys() {
        if reports::validate(v, 2026).is_ok() {
            let x = report(&mut c, v);
            assert_eq!(x["version"], v.as_str());
            if v.starts_with("保险") {
                assert_eq!(x["catalog"]["保险服务收入"].is_object(), v.contains("新"));
                assert_eq!(x["catalog"]["保费收入"].is_object(), v.contains("旧"))
            }
        }
    }
}
#[test]
fn 报表02_利息及减值符号和映射隔离() {
    for (d, t) in [(-10, 0), (0, 10)] {
        let mut c = book(&[
            ("001", "银行存款", 0, 10, 10),
            ("660", "财务费用—利息收入", 0, d, t),
            ("670", "信用减值损失", 0, 10, 0),
        ]);
        let mut x = report(&mut c, GEN);
        for (n, s) in [
            ("信用减值损失", "-10.00"),
            ("财务费用", "-10.00"),
            ("其中：利息收入", "10.00"),
            ("营业利润", "0.00"),
        ] {
            assert_eq!(find(&x, "income", n)[1], s)
        }
        x["settings"]["maps"]["660"] = x["catalog"]["管理费用"].clone();
        x["settings"]["forms"] = json!({"差":"(营业利润+10)*2/4"});
        let mut a = json!({"from":202601,"to":202601,"settings":x["settings"],"save":true});
        let saved = reports::run(&mut c, &a).unwrap();
        assert_eq!(find(&saved, "income", "差")[1], "5.00");
        assert!(reports::config(&c, 2027, GEN)
            .unwrap()
            .maps
            .contains_key("660"));
        assert!(reports::config(&c, 2026, "小企业会计准则")
            .unwrap()
            .maps
            .is_empty());
        assert!(reports::config(&fresh(), 2026, GEN)
            .unwrap()
            .maps
            .is_empty());
        a["settings"]["forms"] = json!({"甲":"乙","乙":"甲"});
        assert!(reports::run(&mut c, &a).is_err());
        assert_eq!(
            report(&mut c, GEN)["settings"]["forms"],
            x["settings"]["forms"]
        );
    }
}
#[test]
fn 报表03_部分结转与次月补转() {
    let mut c = book(&[
        ("001", "银行存款", 100, 90, 20),
        ("410", "利润分配", -100, 20, 0),
        ("411", "本年利润", 0, 0, 60),
        ("601", "主营业务收入", 0, 60, 90),
    ]);
    post(&mut c,"202601,2026-01-01,记,1,001,银行存款,收,90,\n202601,2026-01-01,记,1,601,主营业务收入,收,,90\n202601,2026-01-01,记,2,601,主营业务收入,转,60,\n202601,2026-01-01,记,2,411,本年利润,转,,60\n202601,2026-01-01,记,3,410,利润分配,分配,20,\n202601,2026-01-01,记,3,001,银行存款,分配,,20");
    let x = report(&mut c, GEN);
    assert_eq!(
        x["checks"][0],
        json!([
            "未分配利润",
            "100.00",
            "90.00",
            "-20.00",
            "170.00",
            "170.00",
            "0.00"
        ])
    );
    assert_eq!(find(&x, "balance", "平衡差额")[2], "0.00");
    assert_eq!(find(&x, "balance", "其中：未结转本期损益")[2], "30.00");
    post(&mut c,"202602,2026-02-01,记,1,601,主营业务收入,转,30,\n202602,2026-02-01,记,1,411,本年利润,转,,30");
    let x = reports::run(&mut c, &json!({"from":202602,"to":202602})).unwrap();
    assert_eq!(x["checks"][0][5], "170.00");
    assert_eq!(x["checks"][0][2], "0.00");
    assert!(x["trace"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r[8].as_str().unwrap().contains("由序时账推算")));
}
#[test]
fn 报表03_红字蓝字退回及结转() {
    for red in [true, false] {
        for n in [0, 900] {
            let mut c = book(&[
                ("001", "银行存款", 0, 900, 0),
                ("310", "本年利润", 0, 0, n),
                (
                    "601",
                    "主营业务收入",
                    0,
                    n + if red { 0 } else { 100 },
                    if red { 900 } else { 1000 },
                ),
            ]);
            let ret = if red {
                "202601,2026-01-01,记,3,601,主营业务收入,退,,-100\n202601,2026-01-01,记,3,001,银行存款,退,-100,"
            } else {
                "202601,2026-01-01,记,3,601,主营业务收入,退,100,\n202601,2026-01-01,记,3,001,银行存款,退,,100"
            };
            let transfer = if n > 0 {
                "\n202601,2026-01-01,记,1,601,主营业务收入,转,900,\n202601,2026-01-01,记,1,310,本年利润,转,,900"
            } else {
                ""
            };
            post(&mut c,&format!("202601,2026-01-01,记,2,001,银行存款,收,1000,\n202601,2026-01-01,记,2,601,主营业务收入,收,,1000\n{ret}{transfer}"));
            let x = report(&mut c, GEN);
            assert_eq!(find(&x, "income", "营业收入")[1], "900.00");
            assert_eq!(find(&x, "balance", "未分配利润")[2], "900.00");
        }
    }
}
#[test]
fn 报表03_混合人工联动重导() {
    let mut c = fresh();
    let text="202601,2026-01-01,记,1,601,主营业务收入,转,100,\n202601,2026-01-01,记,1,411,本年利润,转,,100\n202601,2026-01-01,记,1,660,管理费用,转,10,\n202601,2026-01-01,记,1,661,销售费用,转,,10";
    post(&mut c, text);
    let edit = |c: &Connection, s: &str| {
        closing::edit(
            c,
            &json!({"id":scalar(c,"SELECT id FROM entries WHERE code='601'"),"amount":s}),
        )
        .unwrap()
    };
    edit(&c, "0");
    assert_eq!(
        find(&report(&mut c, GEN), "income", "营业收入")[1],
        "-100.00"
    );
    edit(&c, "100");
    let x = report(&mut c, GEN);
    assert_eq!(find(&x, "income", "管理费用")[1], "10.00");
    assert_eq!(find(&x, "income", "销售费用")[1], "-10.00");
    assert_eq!(find(&x, "income", "营业收入")[1], "0.00");
    assert_eq!(scalar(&c, "SELECT count(*) FROM allocation"), 0);
    post(&mut c, text);
    assert_eq!(scalar(&c, "SELECT count(*) FROM closing WHERE manual=1"), 1);
    post(&mut c, &text.replace("100", "101"));
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM pending WHERE kind='人工结转'"),
        1
    );
}
#[test]
fn 报表04_分配隔离与月间联查() {
    let mut c = fresh();
    for p in [202612, 202613] {
        post(&mut c,&format!("{p},2026-12-01,记,1,001,应收账款,销售,113,\n{p},2026-12-01,记,1,601,主营业务收入,销售,,100\n{p},2026-12-01,记,1,222,应交税费,销售,,13"));
    }
    let a = json!({"from":202612,"to":202612,"code":"001"});
    let before = reports::run(&mut c, &a).unwrap();
    for r in sets(&c, "SELECT DISTINCT v FROM entries").unwrap() {
        let lines = counterpart::lines(&c, &r[0]).unwrap();
        let pairs = counterpart::split(&lines, 200);
        counterpart::jobs::store(&c, &r[0], &lines, &pairs, false).unwrap();
        assert_eq!(pairs.len(), 2);
        assert_eq!(lines.len(), 3)
    }
    let x = counterpart::jobs::list(&c, &a).unwrap();
    assert_eq!(x["total"], "4");
    assert_eq!(x["debit"], "226.00");
    assert_eq!(x["credit"], "0.00");
    assert_eq!(before, reports::run(&mut c, &a).unwrap());
    let m = monthly::read(&c, &a).unwrap();
    assert!(monthly::read(&c, &json!({"from":202613,"to":202701})).is_err());
    let trend = monthly::read(&c, &json!({"from":202612,"to":202701,"code":"001"})).unwrap();
    assert!(trend.as_array().unwrap().iter().all(|r| r[0] != 202613));
    assert_eq!(m[0][6], "226.00");
    assert!(m[0][11].as_str().unwrap().contains("含调整期"));
    let q = Query {
        from: 202612,
        to: 202612,
        code: "001".into(),
        side: "借".into(),
        ..q("明细")
    };
    assert_eq!(query(&c, &q).unwrap().len(), 2);
}
#[test]
fn 报表05至08_分时点防重与跨页() {
    let mut c = book(&[
        ("001", "应收账款", 0, 0, 120),
        ("002", "银行存款", 0, 120, 0),
    ]);
    let mut s =
        "期间,科目编码,科目名称,客户,部门,期初余额,借方发生额,贷方发生额,期末余额".to_string();
    for i in 0..120 {
        s += &format!("\n202601,001,应收账款,甲{i},一,0,0,1,-1")
    }
    save(&mut c, vec![sheet("辅助余额", &s)]);
    let x = report(&mut c, GEN);
    assert_eq!(find(&x, "balance", "应收账款")[2], "-120.00");
    let sample = super::path("auditbook");
    db::pack(&c, &sample).unwrap();
    println!("跨页桌面样本 {}", sample.display());
    let mut a = json!({"from":202601,"to":202601,"settings":x["settings"],"save":true});
    a["settings"]["enabled"] = json!(true);
    let x = reports::run(&mut c, &a).unwrap();
    let detail = x["detail"].as_array().unwrap();
    assert_eq!(detail.len(), 120);
    assert_eq!(find(&x, "balance", "预收账款")[2], "120.00");
    a["edits"] = json!(detail
        .iter()
        .step_by(6)
        .map(|d| json!({"id":d["id"],"include":false}))
        .collect::<Vec<_>>());
    let z = reports::run(&mut c, &a).unwrap();
    assert_eq!(find(&z, "balance", "预收账款")[2], "100.00");
    for bad in [
        json!({"amount":"1.5"}),
        json!({"target":"@资产合计"}),
        json!({"target":"@其中：利息收入"}),
        json!({"target":"@自定义公式"}),
    ] {
        a["edits"] = json!([bad]);
        a["edits"][0]["id"] = detail[1]["id"].clone();
        assert!(reports::run(&mut c, &a).is_err())
    }
    a["edits"] = Value::Null;
    let grp = a["settings"]["groups"][0].clone();
    a["settings"]["groups"].as_array_mut().unwrap().push(grp);
    assert!(reports::run(&mut c, &a).is_err());
    a["settings"]["enabled"] = json!(false);
    let z = reports::run(&mut c, &a).unwrap();
    assert_eq!(find(&z, "balance", "应收账款")[2], "-120.00");
    assert_eq!(scalar(&c, "SELECT count(*) FROM marks"), 0);
    save(&mut c, vec![sheet("辅助余额", &s.replace("甲0,", "更名,"))]);
    assert!(scalar(&c, "SELECT count(*) FROM pending WHERE kind='重分类'") > 0)
}
#[test]
fn 报表06_合同税额与普通跨部门() {
    let mut c = book(&[
        ("001", "应收账款", 0, 100, 113),
        ("002", "银行存款", 0, 13, 0),
    ]);
    save(&mut c,vec![sheet("辅助余额","期间,科目编码,科目名称,客户,部门,合同编号,增值税,期初余额,借方发生额,贷方发生额,期末余额\n202601,001,应收账款,甲,东,A,0,0,100,0,100\n202601,001,应收账款,甲,西,B,13,0,0,113,-113")]);
    let x = report(&mut c, GEN);
    let mut a = json!({"from":202601,"to":202601,"settings":x["settings"]});
    a["settings"]["enabled"] = json!(true);
    let x = reports::run(&mut c, &a).unwrap();
    assert_eq!(x["detail"][0]["amount"], "13.00");
    a["settings"]["groups"][0]["target"] = json!("@合同负债");
    let x = reports::run(&mut c, &a).unwrap();
    assert_eq!(find(&x, "balance", "合同负债")[2], "100.00");
    assert_eq!(find(&x, "balance", "其他流动负债")[2], "13.00");
    assert_eq!(find(&x, "balance", "应收账款")[2], "100.00");
    assert_eq!(find(&x, "balance", "平衡差额")[2], "0.00");
}
#[test]
fn 报表08_季度起点取样() {
    let mut c = fresh();
    save(&mut c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202606,001,应收账款,0,0,100,-100\n202606,002,银行存款,0,200,0,200\n202609,001,应收账款,-100,100,0,0\n202609,002,银行存款,200,100,0,300")]);
    let x = reports::run(&mut c, &json!({"from":202607,"to":202609})).unwrap();
    let mut a = json!({"from":202607,"to":202609,"settings":x["settings"]});
    a["settings"]["enabled"] = json!(true);
    let x = reports::run(&mut c, &a).unwrap();
    assert_eq!(
        find(&x, "balance", "资产合计"),
        &json!(["资产合计", "", "200.00", "300.00"])
    );
    assert_eq!(x["detail"][0]["point"], 202606);
}

#[path = "第二批测试.rs"]
mod 第二批;
