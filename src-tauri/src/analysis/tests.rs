use super::*;
fn periods(a: &Value, months: &Set<i64>, flows: &Set<i64>) -> Result<Vec<Period>> {
    periods_with_ranges(
        a,
        months,
        &Coverage {
            flows: flows.clone(),
            journal: flows.clone(),
            ..Default::default()
        },
    )
}
#[test]
fn 年化与缺口() {
    let months = (202501..=202509).collect();
    let p = Period::new(202501, 202509, &months, true).unwrap();
    assert_eq!(365. / (3. * p.factor), 91.25);
    assert_eq!(
        Period::new(
            202501,
            202509,
            &(202501..=202509).filter(|&p| p != 202507).collect(),
            true
        )
        .unwrap()
        .factor,
        12. / 9.
    );
}

#[test]
fn 原账170_按需年化且无发生依据不折算() {
    let months = [202601, 202603].into();
    let args = json!({"kind":3,"from":202601,"to":202603});
    let normal = periods(&args, &months, &months).unwrap();
    assert!(normal[0].ok);
    assert_eq!(normal[0].factor, 1.);
    assert!(!normal[0].label.contains("已年化"));
    let args = json!({"kind":3,"from":202601,"to":202603,"annual":true});
    let annual = periods(&args, &months, &months).unwrap();
    assert_eq!(annual[0].factor, 4.);
    assert!(annual[0].label.contains("已年化"));
    let empty = periods(&args, &months, &Set::new()).unwrap();
    assert!(!empty[0].ok);
    assert_eq!(empty[0].factor, 1.);
    assert!(empty[0].label.contains("不可年化"));
}

#[test]
fn 原账170_余额独立比较且明确零值保留状态() {
    let mut g = Graph::default();
    g.blank("", State::不适用, "");
    let zero = g.report_input(
        &json!({"inactiveItems":["固定资产"]}),
        "固定资产",
        "固定资产",
        "0.00",
        Some(202601),
    );
    assert_eq!(g.0[zero].state, State::无业务);
    assert_eq!(g.0[zero].value, Some(0.));
    let months = [202501, 202601].into();
    let a = json!({"from":202601,"to":202601,"alerts":true,"rules":[{"on":true,"groups":[{"items":[{"key":"本期金额","value":100}]}]}]});
    let p = periods(&a, &months, &Set::new()).unwrap();
    let fs = ["90", "150"].map(|v| {
        let mut f = Frame::default();
        f.order.push("固定资产".into());
        f.points.insert("固定资产".into());
        f.ids.insert("固定资产".into(), g.input("固定资产", v));
        f
    });
    let t = sheets::project(&mut g, &fs, &p, 8, &a).unwrap();
    assert_eq!(g.0[t.rows[0][2]].value, Some(60.));
    assert_eq!(t.hits.len(), 1);
}
#[test]
fn 比较负数及复合() {
    assert_eq!(calc("rate", &[50., -100.]), Some(1.5));
    assert_eq!(calc("rate", &[-200., -100.]), Some(-1.));
    assert_eq!(calc("rate", &[1., 0.]), None);
    for (v, expect) in [(121., 0.1), (488.41, 1.21)] {
        assert!((calc("cagr", &[v, 100., 2.]).unwrap() - expect).abs() < 1e-10)
    }
    for v in [[121., 0., 2.], [121., -1., 2.], [0., 1., 2.], [1., 1., 0.]] {
        assert_eq!(calc("cagr", &v), None)
    }
}

#[test]
fn 分析02至04_十年期间() {
    let months = (2016..=2025)
        .flat_map(|y| (1..=12).map(move |m| y * 100 + m))
        .collect();
    let mut a = json!({"from":202501,"to":202509,"first":2021});
    let p = periods(&a, &months, &months).unwrap();
    assert_eq!(p.len(), 5);
    assert_eq!(p[4].prior, Some(3));
    a["first"] = json!(2016);
    assert_eq!(periods(&a, &months, &months).unwrap().len(), 10);
    let mut gaps = months.clone();
    gaps.remove(&202307);
    let p = periods(&a, &gaps, &gaps).unwrap();
    assert!(p[7].ok && p[8].prior == Some(7) && p[9].prior == Some(8));
    gaps.remove(&202309);
    let p = periods(&a, &gaps, &gaps).unwrap();
    assert!(!p[7].ok && p[8].prior.is_none() && p[8].point_prior == Some(7));
    let mut a = json!({"from":201601,"to":202512,"mode":"环比分析"});
    let p = periods(&a, &months, &months).unwrap();
    assert_eq!(p.len(), 120);
    assert_eq!(p[12].prior, Some(11));
    a["quarter"] = json!(true);
    assert_eq!(periods(&a, &months, &months).unwrap().len(), 40);
    let p=periods(&json!({"from":202501,"to":202509,"mode":"自定义期间","annual":true,"ranges":[[202401,202503],[202501,202509]]}), &months, &months).unwrap();
    assert_eq!(p[0].factor, 1.);
    assert_eq!(p[1].prior, Some(0))
}
#[test]
fn 分析05至07_四条件() {
    let mut a = json!({"alerts":true,"rules":[{"on":true,"join":"或","groups":[{"join":"且","items":[{"key":"变动额","dir":"绝对值","value":500000},{"key":"变动率","dir":"绝对值","value":20},{"key":"本期金额","value":1000000}]},{"items":[{"key":"新增"}]}]}]});
    let hit = |a: &Value, x: f64, y: Option<f64>| !rules::alerts(a, Some(x), y, None).is_empty();
    assert!(hit(&a, 2600000., Some(2000000.)));
    a["rules"][0]["groups"][0]["items"][2]["value"] = json!(3000000);
    assert!(!hit(&a, 2600000., Some(2000000.)));
    assert!(!hit(&a, 4600000., Some(4000000.)));
    a["rules"][0]["groups"][0]["join"] = json!("或");
    assert!(hit(&a, 4600000., Some(4000000.)));
    assert!(hit(&a, 300000., Some(0.)));
    assert!(!hit(&a, 300000., None));
    a["rules"][0]["on"] = json!(false);
    assert!(!hit(&a, 300000., Some(0.)));
    a["rules"][0]["on"] = json!(true);
    a["alerts"] = json!(false);
    assert!(!hit(&a, 300000., Some(0.)));
}
#[test]
fn 分析01_杜邦() {
    for (rev, profit, expected) in [(300., 40., 0.4), (0., -10., -0.1)] {
        let mut g = Graph::default();
        g.input("缺", "");
        let mut f = Frame::default();
        for (k, v) in [
            ("营业收入", rev),
            ("净利润", profit),
            ("期初权益合计", 100.),
            ("权益合计", 100.),
            ("资产合计", 100.),
            ("期初资产合计", 100.),
        ] {
            f.ids.insert(k.into(), g.input(k, &v.to_string()));
        }
        let p = Period::new(202501, 202509, &(202501..=202509).collect(), rev != 0.).unwrap();
        f.derive(&mut g, &p);
        let v = |k| g.0[f.id(k)].value;
        assert_eq!(v("净资产收益率"), Some(expected * p.factor));
        if rev == 0. {
            assert!(v("销售净利率").is_none() && v("杜邦乘积").is_none())
        } else {
            assert_eq!(v("总资产周转天数"), Some(91.25));
            assert_eq!(v("杜邦乘积"), v("净资产收益率"))
        }
    }
}
#[test]
fn 客商唯一性和科目防重() {
    let objects = json!([{"key":"a","year":2025,"type":"客户","code":"001","name":"华兴商贸"},{"key":"b","year":2025,"type":"客户","code":"002","name":"华兴商贸"}]);
    let mut m = json!([{"name":"华兴商贸","label":"华兴","id":"H"}]);
    assert!(parties::validate(arr(&objects), arr(&m), "主").is_err());
    m[0]["code"] = json!("001");
    assert_eq!(
        parties::validate(arr(&objects), arr(&m), "主")
            .unwrap()
            .len(),
        1
    );
    assert!(group_accounts(&json!({"align":[{"year":2025,"code":"1","name":"甲"},{"year":2025,"code":"1","name":"乙"}]})).is_err())
}

#[test]
fn 对照表文件及无疑似静默() {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch("CREATE TABLE config(key TEXT,value TEXT);INSERT INTO config VALUES('账簿','主');CREATE TABLE entries(p INTEGER,dims TEXT);INSERT INTO entries VALUES(202401,'客户:001 华兴商贸'),(202401,'客户:002 华兴商贸')").unwrap();
    let data = parties::directory(&c).unwrap();
    assert_eq!(arr(&data["candidates"]).len(), 0);
    c.execute_batch("INSERT INTO entries VALUES(202501,'客户:001 华兴 商贸（集团）有限公司'),(202501,'客户:003 华兴商贸(集团)公司')").unwrap();
    let data = parties::directory(&c).unwrap();
    assert_eq!(arr(&data["candidates"]).len(), 3);
    for (code, valid) in [("", false), ("001", true)] {
        let path = std::path::PathBuf::from(format!(
            "target/对照{}-{}.csv",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&path,format!("\u{feff}原账套,辅助类别,原编码,原名称,适用年度,统一对象编号,统一名称\n主,客户,{code},华兴商贸,2024,U1,华兴集团")).unwrap();
        let v = parties::read_mapping(&c, &path);
        assert_eq!(v.is_ok(), valid, "{:?}", v)
    }
}
#[test]
fn 结构比缺一列不影响另一列() {
    let mut g = Graph::default();
    g.input("缺", "");
    let mut fs = vec![];
    for (x, y, z) in [(60., 300., 750.), (80., 400., 1000.)] {
        let mut f = Frame::default();
        for (k, n) in [("固定资产", x), ("非流动资产合计", y), ("资产合计", z)] {
            f.ids.insert(k.into(), g.input(k, &n.to_string()));
            f.bases.insert(k.into(), "资产合计".into());
            f.order.push(k.into());
        }
        fs.push(f)
    }
    let a = json!({"from":202501,"to":202501,"structureBase":"非流动资产合计"});
    let ps = periods(
        &a,
        &Set::from([202401, 202501]),
        &Set::from([202401, 202501]),
    )
    .unwrap();
    for missing in [false, true] {
        if missing {
            fs[0].ids.remove("非流动资产合计");
        }
        let t = sheets::project(&mut g, &fs, &ps, 0, &a).unwrap();
        let row = &t.rows[t.names.iter().position(|n| n == "固定资产").unwrap()];
        let v = |j: usize| g.0[row[j]].value;
        assert_eq!(v(1), if missing { None } else { Some(0.2) });
        assert_eq!(v(5), Some(0.2));
        assert_eq!(v(6), if missing { None } else { Some(0.) });
        let b = json!({"structureBase":"资产合计"});
        let t = sheets::project(&mut g, &fs, &ps, 0, &b).unwrap();
        let row = &t.rows[t.names.iter().position(|n| n == "固定资产").unwrap()];
        assert_eq!(g.0[row[1]].value, Some(0.08));
        assert_eq!(g.0[row[5]].value, Some(0.08));
        assert_eq!(g.0[row[6]].value, Some(0.));
        assert!(!g.0[row[6]].percent);
    }
}

#[test]
fn 七版_五态值及负分母() {
    let mut g = Graph::default();
    let na = g.blank("不可比", State::不适用, "不同制度");
    let idle = g.blank("空行", State::无业务, "没有余额与发生额");
    let missing = g.input("缺少期初", "");
    let zero = g.input("红冲", "0");
    let a = g.input("本期", "20");
    let b = g.input("上期", "-100");
    let signed = g.op("占比", "ratio", &[a, b]);
    assert_eq!(g.0[signed].value, Some(-0.2));
    assert!(g.0[signed].reason.contains("负"));
    let rate = g.op("同比", "rate", &[a, b]);
    assert_eq!(g.0[rate].value, Some(1.2));
    for (x, y, expect) in [
        (zero, a, State::有效数值),
        (idle, a, State::无业务),
        (missing, a, State::缺依据),
        (a, zero, State::无法计算),
        (na, a, State::不适用),
    ] {
        let id = g.op("占比", "ratio", &[x, y]);
        assert_eq!(g.0[id].state, expect);
    }
}
#[test]
fn 七版_跨制度不可比与主分母不逐期回退() {
    let mut g = Graph::default();
    g.blank("不适用", State::不适用, "");
    let mut fs = vec![];
    for (v, n) in [
        ("银行·旧准则", "100"),
        ("银行·新准则", ""),
        ("银行·新准则", "200"),
    ] {
        let mut f = Frame {
            version: v.into(),
            ..Default::default()
        };
        for (k, x) in [
            ("利息净收入", n),
            ("手续费及佣金收入", "20"),
            ("利息收入", "300"),
        ] {
            f.ids.insert(k.into(), g.input(k, x));
            f.bases.insert(k.into(), "营业收入".into());
            f.order.push(k.into());
        }
        fs.push(f)
    }
    let a = json!({"from":202601,"to":202601,"structureCategory":"损益结构"});
    let ms = Set::from([202401, 202501, 202601]);
    let ps = periods(&a, &ms, &ms).unwrap();
    let t = sheets::project(&mut g, &fs, &ps, 0, &a).unwrap();
    let r = &t.rows[1];
    assert_eq!(g.0[r[1]].value, Some(0.2));
    assert_eq!(g.0[r[5]].state, State::缺依据);
    assert_eq!(g.0[r[6]].state, State::不适用);
    assert_eq!(g.0[r[10]].value, Some(0.1));
    assert_eq!(g.0[r[11]].state, State::缺依据);
}

#[test]
fn 首波_预警方向和有符号原值() {
    let hit = |dir: &str, op: &str, current: f64, prior: Option<f64>| {
        let a = json!({"alerts":true,"rules":[{"on":true,"groups":[{"items":[
            {"key":"变动率","dir":dir,"op":op,"value":20}
        ]}]}]});
        !rules::alerts(&a, Some(current), prior, None).is_empty()
    };
    let prev = Some(1_000_000.);
    assert!(hit("下降", ">", 700_000., prev));
    assert!(!hit("下降", ">", 800_000., prev));
    assert!(hit("下降", "≥", 800_000., prev));
    assert!(!hit("上升", ">", 700_000., prev));
    assert!(hit("上升", ">", 1_300_000., prev));
    assert!(hit("原值", "<", 700_000., prev));
    assert!(!hit("下降", ">", -1., Some(0.)));
    assert!(!hit("下降", ">", -1., None));
}

#[test]
fn 首波_跨年覆盖隐藏年度且区分同比环比() {
    let ms = (2023..=2026)
        .flat_map(|y| (1..=12).map(move |m| y * 100 + m))
        .collect();
    for (f, t, n, end) in [
        (202501, 202612, 2, 202512),
        (202403, 202603, 3, 202403),
        (202503, 202606, 16, 202503),
        (202507, 202606, 12, 202507),
    ] {
        let a = json!({"mode":"同比分析","from":f,"to":t,"first":2026,"last":2026,"quarter":true});
        let ps = periods(&a, &ms, &ms).unwrap();
        assert_eq!(
            (ps.len(), ps[0].from, ps[0].to, ps[n - 1].to),
            (n, f, end, t)
        );
        assert_eq!(ps[n - 1].prior, Some(n - 2));
    }
}
#[test]
fn 首波_只校验当前期间() {
    let ms = Set::from([202501, 202601]);
    for mode in ["自定义期间", "多年度比较", "分月分季度"] {
        let a =
            json!({"mode":mode,"from":202610,"to":202601,"same":true,"ranges":[[202501,202501]]});
        assert_eq!(periods(&a, &ms, &ms).unwrap()[0].from, 202501);
    }
    assert!(periods(
        &json!({"mode":"自定义期间","ranges":[[202502,202501]]}),
        &ms,
        &ms
    )
    .is_err());
}
#[test]
fn 首波_年化限制和日常表头() {
    let ms = (202501..=202512).collect();
    for kind in [1, 2, 4, 6, 7, 8, 0, 3, 5, 9] {
        let a = json!({"kind":kind,"from":202501,"to":202506,"annual":true});
        let p = &periods(&a, &ms, &ms).unwrap()[0];
        assert_eq!(p.factor, if matches!(kind, 3 | 5 | 9) { 2. } else { 1. });
        assert!(p.label.starts_with("2025年1—6月"));
    }
    assert_eq!(
        Period::new(202501, 202512, &ms, true).unwrap().label,
        "2025年"
    );
    assert_eq!(
        Period::new(202503, 202503, &ms, false).unwrap().label,
        "2025年3月"
    );
}

#[test]
fn 首波_复合增长率按年度间隔只列一次() {
    let mut g = Graph::default();
    g.input("空", "");
    let mut fs = vec![];
    let mut ps = vec![];
    for (p, x) in [(202201, "100"), (202301, "110"), (202501, "133.1")] {
        let mut f = Frame::default();
        f.ids.insert("营业收入".into(), g.input("营业收入", x));
        fs.push(f);
        ps.push(Period::new(p, p, &Set::from([p]), false).unwrap());
        let t = sheets::project(&mut g, &fs, &ps, 6, &json!({})).unwrap();
        assert_eq!(
            t.headers
                .iter()
                .filter(|s| s.contains("复合增长率"))
                .count(),
            usize::from(ps.len() == 3)
        );
        assert_eq!(t.headers.len(), t.rows[0].len());
        if ps.len() == 3 {
            let id = *t.rows[0].last().unwrap();
            assert!((g.0[id].value.unwrap() - 0.1).abs() < 1e-9);
        }
    }
    ps[1].ok = false;
    let t = sheets::project(&mut g, &fs, &ps, 6, &json!({})).unwrap();
    assert!(!t.headers.iter().any(|h| h.contains("复合增长率")));
}

#[test]
fn 图表补充指标不改变原表() {
    let mut g = Graph::default();
    g.blank("缺", State::缺依据, "缺资料");
    let mut fs = vec![];
    for profit in ["20", "30"] {
        let mut f = Frame::default();
        f.plain = true;
        for (k, v) in [
            ("营业利润", profit),
            ("营业收入", "100"),
            ("货币资金", "40"),
            ("流动负债合计", "80"),
        ] {
            f.ids.insert(k.into(), g.input(k, v));
        }
        fs.push(f);
    }
    let months = [202501, 202601].into_iter().collect();
    let mut ps = vec![
        Period::new(202501, 202501, &months, false).unwrap(),
        Period::new(202601, 202601, &months, false).unwrap(),
    ];
    ps[1].prior = Some(0);
    for (kind, value) in [(3, 0.3), (4, 0.5), (6, 0.5)] {
        let series = sheets::chart_metric(&mut g, &fs, &ps, kind);
        assert_eq!(series[1][1], value);
        let id = series[1][0].as_u64().unwrap() as usize;
        assert_eq!(g.0[id].deps.len(), 2);
        if kind == 6 {
            assert!(series[0][1].is_null());
        }
    }
    fs[1].ids.remove("流动负债合计");
    assert!(sheets::chart_metric(&mut g, &fs, &ps, 4)[1][1].is_null());
}
