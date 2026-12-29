use super::*;

#[test]
fn 仅读取可见工作表() {
    let file = path("xlsx");
    let mut wb = rust_xlsxwriter::Workbook::new();
    for name in ["科目余额表", "原始辅助余额", "底稿"] {
        let s = wb.add_worksheet();
        s.set_name(name).unwrap().write(0, 0, name).unwrap();
        if name == "原始辅助余额" {
            s.set_hidden(true);
        } else if name == "底稿" {
            s.set_very_hidden(true);
        }
    }
    wb.save(&file).unwrap();
    let sheets = read(&file).unwrap();
    assert_eq!(sheets.len(), 1);
    assert_eq!(sheets[0].hidden, 2);
    assert_eq!(sheets[0].rows[0][0], "科目余额表");
}

#[test]
fn 仅有可见图表页不算可见工作表() {
    use rust_xlsxwriter::{Chart, ChartType, Workbook};
    let file = path("xlsx");
    let mut wb = Workbook::new();
    wb.add_worksheet().write(0, 0, 1).unwrap().set_hidden(true);
    let mut chart = Chart::new(ChartType::Column);
    chart.add_series().set_values("Sheet1!$A$1:$A$1");
    wb.add_chartsheet()
        .set_active(true)
        .insert_chart(0, 0, &chart)
        .unwrap();
    wb.save(&file).unwrap();
    assert_eq!(
        read(&file).err().unwrap().to_string(),
        "工作簿中没有可见工作表，请检查是否全部被隐藏"
    );
}

#[test]
fn 十二月单月与全年含调整期分开核对() {
    let mut c = fresh();
    let b = preview(
        &mut c,
        vec![
            balance("2025年余额", 50),
            journal(202501, 10),
            journal(202512, 50),
            journal(202513, 5),
        ],
    );
    assert_eq!(b.cards[0].period, "202512");
    assert!(!b.cards[0].cumulative);
    assert_eq!(b.cards[0].cover, "12");
}

#[test]
fn 不接受只填年份且多表报错逐张定位() {
    let mut c = fresh();
    let mut b = Batch::new(&c, vec![balance("2025年", 10), balance("2026年", 20)]).unwrap();
    b.cards[0].period = "2025".into();
    assert!(b.preview(&mut c).is_err());
    assert!(b.cards[0].error.contains("6 位"));
    assert!(b.cards[1].error.contains("2026"));
    assert!(b.commit(&mut c, "更新").is_err());
}

#[test]
fn 借贷总数相同但科目冲突不配期() {
    let mut c = fresh();
    let mut s = balance("2025年", 10);
    s.rows[2][0] = "002".into();
    s.rows[3][0] = "001".into();
    let mut b = Batch::new(&c, vec![s, journal(202501, 10)]).unwrap();
    assert!(b.preview(&mut c).is_err());
    assert!(b.cards[0].period.is_empty());
}

#[test]
fn 空日期列和作废凭证不影响唯一匹配() {
    let mut c = fresh();
    let mut s = balance("2025年", 10);
    s.rows[0].push("日期".into());
    let mut void = journal(202503, 10);
    void.rows[1][12] = "作废".into();
    let b = preview(&mut c, vec![s, journal(202501, 10), void]);
    assert_eq!(b.cards[0].period, "202501");
}

#[test]
fn 跨批累计重算且人工填写优先() {
    let mut c = fresh();
    save(&mut c, vec![journal(202501, 10)]);
    let mut b = preview(&mut c, vec![balance("2025-余额", 30), journal(202502, 20)]);
    assert_eq!(b.cards[0].period, "202502");
    assert!(b.cards[0].cumulative);
    b.cards[1].kind.clear();
    assert!(b.preview(&mut c).is_err());
    assert!(b.cards[0].period.is_empty() && b.cards[0].matched.is_empty());
    b.cards[0].period = "202503".into();
    b.preview(&mut c).unwrap();
    assert_eq!(b.cards[0].period, "202503");
}

#[test]
fn 只有累计列时核对年度且无发生额不能自动填() {
    let mut c = fresh();
    let mut s = balance("2026年余额表", 30);
    s.rows[0][2] = "累计借方".into();
    s.rows[0][3] = "累计贷方".into();
    let b = preview(&mut c, vec![s, journal(202601, 10), journal(202602, 20)]);
    assert!(b.cards[0].cumulative);
    assert_eq!(b.cards[0].period, "202602");
    let mut b = Batch::new(&c, vec![balance("2026年余额", 0), journal(202601, 0)]).unwrap();
    assert!(b.preview(&mut c).is_err());
    assert_eq!(b.cards[0].period, "");
}

#[test]
fn 非法年月不能变成调整期() {
    let mut c = fresh();
    let mut b = Batch::new(&c, vec![balance("余额表", 10)]).unwrap();
    for manual in ["20251", "202500", "1234", "2025123", "abcd"] {
        b.cards[0].period = manual.into();
        let err = format!("{:#}", b.preview(&mut c).unwrap_err());
        assert!(err.contains("期间") || err.contains("年月"));
        assert!(!err.contains("parse") && !err.contains("invalid"));
    }
}

fn balance(name: &str, n: i64) -> Sheet {
    sheet(name,&format!("科目编码,科目名称,借方发生额,贷方发生额\n00,上级,{n},{n}\n001,应收,{n},0\n002,收入,0,{n}"))
}

#[test]
fn 首批_无年份跨批逐科唯一配期与多解() {
    let mut c = fresh();
    save(&mut c, vec![journal(202501, 10)]);
    let b = preview(&mut c, vec![balance("科目余额表", 20), journal(202601, 20)]);
    assert_eq!(b.cards[0].period, "202601");
    let mut b = Batch::new(&c, vec![balance("科目余额表", 10), journal(202601, 10)]).unwrap();
    assert!(b.preview(&mut c).is_err());
    assert!(b.cards[0].period.is_empty());
}

#[test]
fn 全年与一季度同批按末级配期() {
    let mut c = fresh();
    let mut sheets = vec![
        balance("2025年_科目余额表.xlsx", 120),
        balance("2026_余额表.xlsx", 30),
    ];
    sheets.extend((1..=12).map(|m| journal(202500 + m, 10)));
    sheets.extend((1..=3).map(|m| journal(202600 + m, 10)));
    let b = preview(&mut c, sheets);
    assert_eq!(b.cards[0].period, "202512");
    assert_eq!(b.cards[1].period, "202603");
    assert!(b.cards[0].cumulative && b.cards[1].cumulative);
    assert_eq!(
        scalar(&c, "SELECT min(firstp) FROM stage WHERE k='B'"),
        202501
    );
}

#[test]
fn 单月按单月且原账与同批重叠不重复() {
    let mut c = fresh();
    save(&mut c, vec![journal(202506, 40)]);
    for mut sheets in [vec![], vec![journal(202506, 40)]] {
        let mut s = balance("余额表", 40);
        s.sheet = "2025-余额表".into();
        sheets.push(s);
        let b = preview(&mut c, sheets);
        let card = b.cards.last().unwrap();
        assert_eq!(card.period, "202506");
        assert!(!card.cumulative);
    }
}

#[test]
fn 辅助匹配与调整期纳入全年() {
    let mut c = fresh();
    let mut s = balance("辅助余额表", 30);
    s.rows.insert(0, vec!["2025年度".into()]);
    let mut v = journal(202503, 30);
    v.file = "辅助明细账".into();
    let b = preview(&mut c, vec![s, v, journal(202503, 80)]);
    assert_eq!(b.cards[0].period, "202503");
    let b = preview(
        &mut c,
        vec![
            balance("2025年余额", 65),
            journal(202501, 10),
            journal(202512, 50),
            journal(202513, 5),
        ],
    );
    assert_eq!(b.cards[0].period, "202512");
    assert!(b.cards[0].cumulative);
    assert_eq!(b.cards[0].cover, "13");
}

#[test]
fn 缺配套或不一致或有歧义均不猜测() {
    let mut c = fresh();
    for (rows, msg) in [
        (vec![], "未找到 2025 年"),
        (vec![journal(202501, 11)], "不一致"),
        (vec![journal(202501, 10), journal(202502, 10)], "多个"),
    ] {
        let mut b = Batch::new(
            &c,
            std::iter::once(balance("2025_余额.xlsx", 10))
                .chain(rows)
                .collect(),
        )
        .unwrap();
        let err = format!("{:#}", b.preview(&mut c).unwrap_err());
        assert!(err.contains(msg) && !err.contains("parse"), "{err}");
        assert!(b.cards[0].period.is_empty() && b.summary.is_null());
    }
}

#[test]
fn 缺期间和超长金额不带英文错误() {
    let mut c = fresh();
    let mut b = Batch::new(&c, vec![balance("余额表", 10)]).unwrap();
    let err = format!("{:#}", b.preview(&mut c).unwrap_err());
    assert!(err.contains("6 位") && !err.contains("parse"), "{err}");
    let err = format!(
        "{:#}",
        importer::parse::amount(&"9".repeat(80)).unwrap_err()
    );
    assert_eq!(err, "金额超限");
}

fn 混合余额表() -> Sheet {
    sheet(
        "2026年_科目余额表.xlsx",
        "科目编码,科目名称,累计借方,累计贷方,客户\n001,应收,30,0,\n001,应收,10,0,甲\n001,应收,20,0,乙\n002,收入,0,30,",
    )
}

#[test]
fn 同码科目和辅助不重复计入累计且保留明细() {
    let mut c = fresh();
    let b = preview(
        &mut c,
        vec![混合余额表(), journal(202601, 10), journal(202602, 20)],
    );
    assert_eq!(b.cards[0].period, "202602");
    assert!(b.cards[0].cumulative);
    b.commit(&mut c, "更新").unwrap();
    assert_eq!(scalar(&c, "SELECT count(*) FROM entries WHERE k='B'"), 2);
    assert_eq!(scalar(&c, "SELECT count(*) FROM entries WHERE k='H'"), 2);
    assert_eq!(
        scalar(&c, "SELECT sum(dr) FROM entries WHERE k='H'"),
        300000
    );
}

#[test]
fn 同表部分科目只有辅助时按科目补足且不依赖行序() {
    let mut c = fresh();
    let mut s = 混合余额表();
    s.rows.remove(1);
    s.rows.insert(
        3,
        vec![
            "002".into(),
            "收入".into(),
            "0".into(),
            "30".into(),
            "丙".into(),
        ],
    );
    let b = preview(&mut c, vec![s, journal(202601, 30)]);
    assert_eq!(b.cards[0].period, "202601");
}

#[test]
fn 同码辅助不能掩盖科目发生额差异() {
    let mut c = fresh();
    let mut s = 混合余额表();
    s.rows[1][2] = "0".into();
    let mut b = Batch::new(&c, vec![s, journal(202601, 30)]).unwrap();
    assert!(b
        .preview(&mut c)
        .unwrap_err()
        .to_string()
        .contains("不一致"));
    assert!(b.cards[0].period.is_empty());
}

#[test]
fn 独立辅助余额表多户按科目汇总匹配单月() {
    let mut c = fresh();
    let s = sheet(
        "2026年_辅助余额表.xlsx",
        "科目编码,科目名称,借方发生额,贷方发生额,客户\n001,应收,10,0,甲\n,,20,0,乙\n002,收入,0,30,丙",
    );
    let mut j = journal(202603, 30);
    j.file = "辅助明细账".into();
    let b = preview(&mut c, vec![s, j]);
    assert_eq!(b.cards[0].period, "202603");
    assert!(!b.cards[0].cumulative);
    assert_eq!(scalar(&c, "SELECT count(*) FROM stage WHERE k='H'"), 3);
}
