use super::*;
use counterpart::{split, subset, Line};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
#[test]
fn 首批_报表损益别名与结转一致() {
    for name in ["营业收入", "营业成本", "利息费用", "公允价值变动收益"] {
        assert!(closing::income(name), "{name}");
    }
    assert!(!closing::income("以前年度损益调整"));
}
#[test]
fn 首批_双向红字与反向收入都归收入侧() {
    for reversal in [(-10, 0), (0, 10)] {
        let rows = [
            ("主营业务收入", (70, 0)),
            ("主营业务收入", (40, 0)),
            ("主营业务收入", reversal),
            ("管理费用", (0, 40)),
            ("销售费用", (0, 20)),
            ("本年利润", (0, 100)),
            ("本年利润", (60, 0)),
        ]
        .map(|(name, (dr, cr))| Line {
            name: name.into(),
            dr,
            cr,
            ..Default::default()
        });
        assert!(closing::detect(&rows, 100).iter().all(|x| x.0 != 0));
        let pairs = split(&rows, 200);
        assert_eq!(pairs.len(), 5);
        for i in 0..5 {
            let j = if i < 3 { 5 } else { 6 };
            assert!(pairs
                .iter()
                .any(|e| e.i == i && e.j == j || e.i == j && e.j == i));
        }
    }
}
#[test]
fn 四位取偶与投票边界和超时() {
    for (s, n) in [("1.00005", 10000), ("1.00015", 10002), ("-0.00015", -2)] {
        assert_eq!(importer::parse::amount(s).unwrap(), Some(n))
    }
    let until = Instant::now() + Duration::from_millis(200);
    let vote = |scores: &[[i64; 3]]| {
        counterpart::winner_until(
            &scores.iter().map(|v| v.map(Some)).collect::<Vec<_>>(),
            until,
        )
    };
    assert_eq!(vote(&[[501, 500, 0], [0, 0, 0]]), None);
    assert_eq!(vote(&[[501, 501, 0], [0, 0, 0]]), Some(0));
    assert_eq!(
        vote(&[[2000, 1000, 0], [0, 2000, 1000], [1000, 0, 2000]]),
        None
    );
    assert_eq!(
        vote(&[[10000, 0, 0], [0, 10000, 10000], [5000, 5000, 5000]]),
        Some(1)
    );
    let r = [
        Line {
            name: "管理费用".into(),
            dr: 100,
            ..Default::default()
        },
        Line {
            name: "本年利润".into(),
            cr: 100,
            ..Default::default()
        },
    ];
    assert!(closing::detect(&r, 0)
        .iter()
        .all(|(n, s)| *n == 0 && s.contains("超时")));
    let large = vec![
        Line {
            name: "管理费用".into(),
            dr: 1,
            ..Default::default()
        };
        3000
    ];
    let clock = Instant::now();
    let out = split(&large, 200);
    println!(
        "3000行限时实测 {:?}，待核 {} 行",
        clock.elapsed(),
        out.len()
    );
    assert_eq!(out.len(), 3000);
    // 快速机器有可能在 200 毫秒内完成。用已到期的预算稳定覆盖超时分支。
    assert!(out.iter().all(|e| e.why.contains("待核")));
    assert!(split(&large,0).iter().all(|e| e.why.contains("超时")));
    assert_eq!(
        subset(
            &[4, 4, 4, 6],
            10,
            Instant::now() + Duration::from_millis(10)
        ),
        Some(vec![0, 3])
    );
}
#[test]
fn 多行费用交错独立配平不得整组剔除() {
    let rows = [
        ("管理费用", 30, 0),
        ("主营业务收入", 100, 0),
        ("财务费用", 45, 0),
        ("销售费用", 0, 75),
        ("其他收益", 23, 0),
        ("本年利润", 0, 123),
    ]
    .map(|(name, dr, cr)| Line {
        name: name.into(),
        dr,
        cr,
        ..Default::default()
    });
    assert!(closing::detect(&rows, 20)
        .iter()
        .all(|(n, s)| *n == 0 && s.contains("待核")));
}
#[test]
fn 权益范围与金融损益() {
    assert_eq!(counterpart::RULES.income.len(), 51);
    for s in &counterpart::RULES.income {
        assert!(closing::income(s))
    }
    for s in [
        "利润分配—应付股利",
        "利润分配差额",
        "本年利润其他",
        "其他综合收益",
        "未分配利润调整",
    ] {
        assert!(!closing::equity(s))
    }
    assert!(closing::equity("4104.15 未分配利润"));
}
fn golden(log: bool) {
    let mut evidence = vec![];
    let data: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/counterpart_golden/cases.json"
    ))
    .unwrap();
    let more: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/counterpart_golden/extended.json"
    ))
    .unwrap();
    let mut failed = vec![];
    for case in data["cases"]
        .as_array()
        .unwrap()
        .iter()
        .chain(more["cases"].as_array().unwrap())
    {
        let rows = case["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| Line {
                id: r[0].as_i64().unwrap(),
                name: r[1].as_str().unwrap().into(),
                dr: r[2].as_i64().unwrap(),
                cr: r[3].as_i64().unwrap(),
                party: r[4].as_str().unwrap_or("").into(),
                memo: r[5].as_str().unwrap().into(),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        let edges = split(&rows, if case["label"] == "超时" { 0 } else { 200 });
        if case["label"] == "超时" {
            assert!(edges.iter().all(|e| e.why.contains("超时")));
            assert_eq!(
                edges.iter().map(|e| e.a.abs() + e.b.abs()).sum::<i64>(),
                4000000
            );
            evidence.push(json!({"样本":case["label"],"原行":case["rows"],"旧输出":case["output"],"未决行":edges.len(),"实际待核":edges.iter().map(|e|json!([rows[e.i].id,e.a,e.b,e.why])).collect::<Vec<_>>(),"状态":"强制超时，单验待核和金额守恒"}));
            continue;
        }
        let mut actual = vec![];
        let mut details = vec![];
        for e in edges {
            let x = &rows[e.i];
            let y = &rows[e.j];
            let pending = e.why.contains("待核");
            details.push(json!([x.id, y.id, e.a, e.b, e.why]));
            if (case["fix"] == "" || case["fix"].is_null()) && case["label"] != "结转与异常157"
            {
                for (x, y) in [(x, y), (y, x)] {
                    let old = case["output"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|q| q[0] == x.id && q[4] == y.name)
                        .map(|q| q[5].as_str().unwrap().contains("待核"));
                    if old != Some(pending) {
                        failed.push(&case["label"])
                    }
                }
            }
            for (a, b, v) in [(x, y, e.a), (y, x, e.b)] {
                actual.push(json!([
                    a.id,
                    a.name,
                    if a.dr != 0 { v } else { 0 },
                    if a.cr != 0 { -v } else { 0 },
                    b.name
                ]));
            }
            if case["label"] == "同额客户" {
                assert_eq!(x.party, y.party)
            }
        }
        let mut expected: Vec<Value> = case["output"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| json!(&r.as_array().unwrap()[..5]))
            .collect();
        if case["label"] == "四位" {
            expected = vec![
                json!([1, "应收账款", 100000, 0, "主营业务收入"]),
                json!([2, "主营业务收入", 0, 100000, "应收账款"]),
                json!([1, "应收账款", 40, 0, "应交税费"]),
                json!([3, "应交税费", 0, 40, "应收账款"]),
            ]
        }
        if case["label"].as_str().unwrap().starts_with("混合") || case["label"] == "结转与异常157"
        {
            expected = vec![
                json!([1, "主营业务收入", 1000000, 0, "本年利润"]),
                json!([2, "本年利润", 0, 1000000, "主营业务收入"]),
                json!([3, "管理费用", 100000, 0, "销售费用"]),
                json!([4, "销售费用", 0, 100000, "管理费用"]),
            ];
            let tags = closing::detect(&rows, 20);
            assert_eq!(tags[0].0, 1000000);
            assert_eq!(tags[2].0, 0);
            assert!(tags[3].1.contains("待核"));
        }
        actual.sort_by_key(Value::to_string);
        expected.sort_by_key(Value::to_string);
        let label = case["label"].as_str().unwrap();
        let tags = closing::detect(&rows, 20);
        let mut compare = vec![];
        for (line, &(amt, why)) in rows.iter().zip(&tags) {
            // 原版混合业务部分只标标准模板，因此按原行与实际配对另验独立结转。
            let old = case["output"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|q| q[0] == line.id)
                .collect::<Vec<_>>();
            let old_closed = old
                .iter()
                .any(|q| q[5].as_str().unwrap().contains("损益结转") || q[5] == "结转损益规则");
            let should_close = match label {
                "凭证内分录识别96" | "凭证内分录识别110" | "结转与异常79" | "结转与异常157" => {
                    line.id <= 2
                }
                "结转与异常72" => line.id <= 3,
                "结转与异常116" => ![2, 4].contains(&line.id),
                x if x.starts_with("混合") => line.id <= 2,
                _ => old_closed,
            };
            let amount = if should_close { line.net() } else { 0 };
            assert_eq!(amt, amount, "{label} 第{}行 {why}", line.id);
            let annual =
                matches!(label, "年度" | "结转与异常70") || label == "结转与异常79" && line.id >= 3;
            assert_eq!(why == "年度权益转账", annual, "{label} 第{}行", line.id);
            compare.push(json!([line.id, old_closed, amount, amt, why, amt - amount]));
        }
        evidence.push(json!({"样本":case["label"],"凭证":case["key"],"原行":case["rows"],"旧输出":case["output"],"验收预期":expected,"实际":actual,"配对依据":details,"结转对照":compare,"纠错":case["fix"]}));
        if actual != expected {
            println!("{} 实际 {actual:?}", case["label"]);
            failed.push(&case["label"])
        }
    }
    assert!(failed.is_empty(), "{failed:?}");
    if log {
        if let Ok(path) = std::env::var("STAGE2_EVIDENCE") {
            let file = std::fs::File::create_new(path).unwrap();
            serde_json::to_writer_pretty(
                file,
                &json!({"提交":data["source"],"每元":10000,"差异数":failed.len(),"结果":evidence}),
            )
            .unwrap();
        }
    }
    for sample in data["search"].as_array().unwrap() {
        let v: Vec<i64> = serde_json::from_value(sample["amounts"].clone()).unwrap();
        assert_eq!(
            subset(&v, 100040, Instant::now() + Duration::from_millis(200)),
            Some(vec![0, 1])
        );
    }
}
#[test]
fn 冻结逐行及并行保序() {
    golden(true);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| golden(false));
        }
    });
}
#[test]
fn 公式及制度() {
    assert!(reports::validate("政府双轨", 2026).is_err());
    assert!(reports::validate("民非·2026新制度", 2025).is_err());
    assert!(reports::formula::evaluate(
        &serde_json::from_value(json!({"甲":"乙","乙":"甲"})).unwrap(),
        &Default::default()
    )
    .is_err());
}
