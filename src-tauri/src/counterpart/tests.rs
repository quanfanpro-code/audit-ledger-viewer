use super::*;

fn row(name: &str, n: i64, memo: &str) -> Line {
    Line {
        name: name.into(),
        dr: n.max(0),
        cr: (-n).max(0),
        memo: memo.into(),
        ..Default::default()
    }
}
fn end() -> Instant {
    Instant::now() + Duration::from_secs(2)
}

#[test]
fn 平衡子集完整且超限不交半份结果() {
    for v in [
        vec![12, -2, -10, 4, -4],
        vec![1, -1, 1, -1, 2, -2, 0],
        vec![i64::MAX, -i64::MAX, 1, -1],
    ] {
        let expected = (1u64..1 << v.len())
            .filter(|m| {
                m.count_ones() >= 2
                    && v.iter()
                        .enumerate()
                        .filter(|(i, _)| m & (1 << i) != 0)
                        .map(|(_, x)| *x as i128)
                        .sum::<i128>()
                        == 0
            })
            .collect::<BTreeSet<_>>();
        assert_eq!(
            search::balanced(&v, end())
                .unwrap()
                .into_iter()
                .collect::<BTreeSet<_>>(),
            expected
        );
    }
    for n in [24, 37, 100] {
        let v = (0..n)
            .map(|i| if i % 2 == 0 { 1 } else { -1 })
            .collect::<Vec<_>>();
        assert!(search::balanced(&v, end()).is_none());
    }
}
#[test]
fn 红字先超额再抵销() {
    assert_eq!(subset(&[12, -2, 7], 10, end()), Some(vec![0, 1]));
}
#[test]
fn 候选池外两笔可直接配平() {
    let mut amounts = vec![80; 98];
    amounts.extend([51, 49]);
    assert_eq!(subset(&amounts, 100, end()), Some(vec![98, 99]));
}
#[test]
fn 三十六个候选仍能求出跨半区唯一解() {
    let values = (0..36).map(|i| 1i64 << i).collect::<Vec<_>>();
    assert_eq!(subset(&values, (1 << 35) + 3, end()), Some(vec![0, 1, 35]));
}
#[test]
fn 大额无解不展开全表() {
    assert_eq!(SPLIT_MS, 30_000);
    let data = (0..100).map(|i| 2i64 << (i % 40)).collect::<Vec<_>>();
    let deadline = Instant::now() + Duration::from_millis(500);
    assert!(subset(&data, (1 << 39) + 1, deadline).is_none());
    assert!(Instant::now() < deadline);
}
#[test]
fn 多笔费用独立配平全部保留待核() {
    let r = [
        row("管理费用", 30, ""),
        row("主营业务收入", 100, ""),
        row("财务费用", 45, ""),
        row("销售费用", -75, ""),
        row("其他收益", 23, ""),
        row("本年利润", -123, ""),
    ];
    let pairs = split(&r, SPLIT_MS);
    assert!(!pairs.is_empty() && pairs.iter().all(|e| e.why.contains("待核")));
}
#[test]
fn 全员精确组合优先于一分容差() {
    let r = [
        row("应收账款", 100000, ""),
        row("主营业务收入", -99900, ""),
        row("应交税费", -100, ""),
        row("甲", 50000, ""),
        row("乙", -49990, ""),
    ];
    let pairs = split(&r, SPLIT_MS);
    assert_eq!(pairs.len(), 3);
    for (j, n) in [(1, 99900), (2, 100)] {
        assert!(pairs
            .iter()
            .any(|e| e.i == 0 && e.j == j && e.a == n && e.b == -n));
    }
    assert!(pairs
        .iter()
        .any(|e| e.i == 3 && e.j == 4 && e.a == 50000 && e.b == -49990));
}
#[test]
fn 容差组合保留尾差() {
    let r = [
        row("应收账款", 100050, ""),
        row("主营业务收入", -60000, ""),
        row("应交税费", -40000, ""),
    ];
    let edges = split(&r, 200);
    assert_eq!(
        edges
            .iter()
            .filter(|e| e.i != e.j && !e.why.contains("待核"))
            .count(),
        2
    );
    assert!(edges.iter().any(|e| e.i == 0 && e.j == 0 && e.a == 50));
}
#[test]
fn 四十行交错按单据完整分组() {
    let r: Vec<_> = (0..40)
        .map(|i| {
            row(
                ["管理费用", "主营业务成本", "银行存款", "库存商品"][i / 20 * 2 + i % 2],
                if i < 20 { 100 } else { -100 },
                &format!(
                    "{} 合同号HT-{:03}",
                    if i % 2 == 0 {
                        if i < 20 {
                            "支付办公费"
                        } else {
                            "付办公费"
                        }
                    } else {
                        "结转销售成本"
                    },
                    i % 20
                ),
            )
        })
        .collect();
    assert_eq!(
        groups(&r, end()),
        (0..20).map(|i| vec![i, i + 20]).collect::<Plan>()
    );
}
#[test]
fn 标准关系检查容量及平衡() {
    let mut r = [
        row("管理费用", 20, ""),
        row("销售费用", 80, ""),
        row("银行存款", -20, ""),
        row("长期待摊费用", -80, ""),
    ];
    let supported = |r: &[Line]| judge::flow(r, &[0, 1, 2, 3], end(), None).is_some();
    assert!(!supported(&r));
    r[2].cr = 80;
    r[3].cr = 20;
    assert!(supported(&r));
    r[2].cr = 81;
    assert!(!supported(&r));
}
#[test]
fn 客户与供应商分维度核对且不同客户仍冲突() {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch("CREATE TABLE closing(id,amt,manual);
 CREATE TABLE entries(id,k,v,day,word,no,code,name,dr,cr,memo,party,dims);
 INSERT INTO entries VALUES(1,'J','v','','','','1','合同履约成本',80,0,'采购','甲','客户:甲'),(2,'J','v','','','','2','进项税',20,0,'采购','',''),(3,'J','v','','','','3','应付账款',0,100,'采购','乙','供应商:乙')").unwrap();
    let edges = || split(&lines(&c, "v").unwrap(), 1000);
    assert!(edges().iter().all(|e| !e.why.contains("待核")));
    c.execute("UPDATE entries SET dims='客户:乙' WHERE id=3", [])
        .unwrap();
    assert!(edges().iter().any(|e| e.why.contains("待核")));
}
#[test]
fn 标准组可按整数流分配但辅助冲突仍待核() {
    let mut r = [
        row("管理费用", 35, "折旧"),
        row("管理费用", 65, "折旧"),
        row("累计折旧", -20, "折旧"),
        row("累计折旧", -80, "折旧"),
    ];
    assert!(split(&r, 1000).iter().all(|e| !e.why.contains("待核")));
    r[0].party = "甲".into();
    r[2].party = "乙".into();
    r[3].party = "乙".into();
    assert!(split(&r, 1000).iter().any(|e| e.why.contains("待核")));
}
#[test]
fn 全角冲销与新业务隔离() {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch("CREATE TABLE closing(id,amt,manual);
 CREATE TABLE entries(id,k,v,day,word,no,code,name,dr,cr,memo,party,dims);
 INSERT INTO entries VALUES(1,'J','v','2026-01-02','记','记-007.0','1','甲',100,0,'旧','',''),(2,'J','v','2026-01-02','记','记-007.0','2','乙',0,100,'旧','','')").unwrap();
    let mut r = [
        row("甲", -100, "［红冲 ２０２６/１/２ 记－７号凭证］旧"),
        row("乙", 100, "【冲回2026.01.02 记-0007号凭证】旧"),
        row("丙", 100, "新"),
        row("丁", -100, "新"),
    ];
    for (i, x) in r.iter_mut().enumerate() {
        x.day = "2026-02-01".into();
        x.code = (i + 1).to_string();
    }
    let out = jobs::reverse(&c, &r, 1000).unwrap();
    assert!(
        out.iter()
            .any(|e| e.why == "原凭证冲销" && e.i == 0 && e.j == 1),
        "{out:?}"
    );
    assert!(out.iter().any(|e| e.i == 2 && e.j == 3));
    c.execute_batch("INSERT INTO entries VALUES(3,'J','dup','2026-01-20','记','8','1','甲',0,100,'【冲销2026年1月2日 记-7号凭证】旧','','')").unwrap();
    let duplicate = jobs::reverse(&c, &r, 1000).unwrap();
    assert!(duplicate.iter().all(|e| e.why != "原凭证冲销"));
    c.execute("UPDATE entries SET memo='其他' WHERE id=3", [])
        .unwrap();
    r[0].memo = "【冲销2026-02-31 记-7号凭证】旧".into();
    assert_eq!(
        jobs::reverse(&c, &r, 1000)
            .unwrap()
            .iter()
            .filter(|e| e.why.contains("待核"))
            .count(),
        2
    );
}
