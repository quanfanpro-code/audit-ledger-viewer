use super::*;

#[test]
fn 二次复审_撤销过账与未过账按原身份处理() {
    for state in ["已撤销过账", "未过账", "撤销过账", "未记账"] {
        let mut c = fresh();
        save(&mut c, vec![journal(202603, 10)]);
        let mut j = journal(202603, 10);
        for row in &mut j.rows[1..] {
            row[12] = state.into();
        }
        let b = preview(&mut c, vec![j]);
        assert_eq!(b.summary["voidUpdates"][0][2], "记0001", "{state}");
        b.commit(&mut c, "更新").unwrap();
        assert_eq!(scalar(&c, "SELECT count(*) FROM entries"), 0);
        assert_eq!(scalar(&c, "SELECT count(*) FROM flows"), 0);
    }
    let mut c = fresh();
    save(&mut c, vec![journal(202603, 10)]);
    let mut j = journal(202603, 10);
    for row in &mut j.rows[1..] {
        row[3] = "2026-03-15".into();
        row[12] = "作废".into();
    }
    let b = preview(&mut c, vec![j]);
    assert_eq!(b.summary["protected"][0][2], "2");
    assert!(b.cards[0].warning.contains("无法唯一对应旧凭证"));
    b.commit(&mut c, "更新").unwrap();
    assert_eq!(scalar(&c, "SELECT sum(dr) FROM flows"), 100000);
}

#[test]
fn 二次复审_混合状态跨来源各行均定位() {
    let mut c = fresh();
    let normal = journal(202603, 10);
    let mut cancelled = journal(202603, 10);
    cancelled.rows.pop();
    cancelled.rows[1][12] = "作废".into();
    cancelled.file = "补充表".into();
    let b = preview(&mut c, vec![normal, cancelled]);
    assert_eq!(b.cards[0].status_conflicts, vec![2, 3]);
    assert_eq!(b.cards[1].status_conflicts, vec![2]);
    b.commit(&mut c, "更新").unwrap();
    assert_eq!(importer::raw(&c, 2).unwrap().1.status_conflicts, vec![2]);
}

#[test]
fn 二次复审_全作废更新限同号补新仅归档() {
    for other_month in [false, true] {
        for mode in ["更新", "补新"] {
            let mut c = fresh();
            let mut previous = journal(202603, 10);
            let mut second = journal(202603, 30);
            for row in &mut second.rows[1..] {
                row[5] = "0002".into();
            }
            previous.rows.extend(second.rows.into_iter().skip(1));
            save(&mut c, vec![previous]);
            let mut cancelled = journal(202603, 10);
            for row in &mut cancelled.rows[1..] {
                row[12] = "已作废".into();
            }
            let mut sheets = vec![cancelled];
            if other_month {
                sheets.push(journal(202602, 20));
            }
            let b = preview(&mut c, sheets);
            assert_eq!(b.summary["direct"], false);
            assert_eq!(b.summary["overlap"][0][1], "202603");
            assert_eq!(
                b.summary["voidUpdates"][0],
                serde_json::json!(["J", "202603", "记0001", "2"])
            );
            assert_eq!(b.summary["protected"][0][2], "2");
            assert!(b.summary["modes"]["补新"].is_object());
            b.commit(&mut c, mode).unwrap();
            assert_eq!(
                scalar(
                    &c,
                    "SELECT count(*) FROM entries WHERE p=202603 AND no='0001'"
                ),
                if mode == "更新" { 0 } else { 2 }
            );
            assert_eq!(
                scalar(
                    &c,
                    "SELECT count(*) FROM entries WHERE p=202603 AND no='0002'"
                ),
                2
            );
            assert_eq!(
                scalar(&c, "SELECT sum(dr) FROM flows WHERE p=202603"),
                if mode == "更新" { 300000 } else { 400000 }
            );
            assert_eq!(
                scalar(&c, "SELECT count(*) FROM entries WHERE p=202602"),
                if other_month { 2 } else { 0 }
            );
            assert_eq!(importer::raw(&c, 2).unwrap().0.rows[1][12], "已作废");
        }
    }
}

#[test]
fn 二次复审_全作废仅原凭证清除对应月发生() {
    let mut c = fresh();
    save(&mut c, vec![journal(202603, 10)]);
    let mut j = journal(202603, 10);
    for row in &mut j.rows[1..] {
        row[12] = "作废".into();
    }
    let b = preview(&mut c, vec![j]);
    assert_eq!(b.summary["changes"][0][2], "2");
    b.commit(&mut c, "更新").unwrap();
    assert_eq!(scalar(&c, "SELECT count(*) FROM entries WHERE p=202603"), 0);
    assert_eq!(scalar(&c, "SELECT count(*) FROM flows WHERE p=202603"), 0);
    assert_eq!(scalar(&c, "SELECT count(*) FROM sources"), 2);
}

#[test]
fn 二次复审_混合状态三行均有来源定位() {
    for i in 1..=3 {
        let mut c = fresh();
        let mut j = journal(202603, 10);
        j.rows.push(j.rows[1].clone());
        j.rows[i][12] = "作废".into();
        let b = preview(&mut c, vec![j]);
        assert_eq!(b.cards[0].status_conflicts, vec![2, 3, 4]);
        b.commit(&mut c, "更新").unwrap();
        assert_eq!(
            importer::raw(&c, 1).unwrap().1.status_conflicts,
            vec![2, 3, 4]
        );
        assert_eq!(scalar(&c, "SELECT count(*) FROM entries"), 2);
    }
}

#[test]
fn 复审_同账期多个凭证冲突只影响原凭证() {
    let mut c = fresh();
    let numbered = |no: &str, n: i64| {
        let mut s = journal(202602, n);
        for row in &mut s.rows[1..] {
            row[5] = no.into();
        }
        s
    };
    let mut a = numbered("1", 10);
    a.rows.extend(numbered("2", 20).rows.into_iter().skip(1));
    let mut b = numbered("1", 10);
    b.rows.extend(numbered("3", 30).rows.into_iter().skip(1));
    b.file = "另表".into();
    save(&mut c, vec![a, b]);
    assert_eq!(
        scalar(&c, "SELECT sum(dr) FROM entries WHERE k='J'"),
        600000
    );
    assert_eq!(scalar(&c, "SELECT count(*) FROM entries WHERE no='1'"), 2);
    let b = preview(
        &mut c,
        vec![numbered("1", 11), numbered("1", 15), numbered("4", 40)],
    );
    b.commit(&mut c, "更新").unwrap();
    assert_eq!(scalar(&c, "SELECT count(*) FROM entries WHERE no='4'"), 2);
    assert_eq!(
        scalar(&c, "SELECT sum(dr) FROM entries WHERE k='J'"),
        1000000
    );
    assert_eq!(scalar(&c, "SELECT count(*) FROM sources"), 5);
}

#[test]
fn 复审_余额版本冲突按科目及辅助明细隔离() {
    let mut c = fresh();
    let mut sheets = vec![];
    for (n, m) in [(11, 22), (15, 22)] {
        sheets.push(sheet(
            "余额",
            &format!("期间,科目编码,期末余额\n202601,甲,{n}\n202601,乙,{m}"),
        ));
        sheets.push(sheet(
            "辅助余额",
            &format!("期间,科目编码,客户,期末余额\n202601,甲,A,{n}\n202601,甲,B,{m}"),
        ));
    }
    save(&mut c, sheets);
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM entries WHERE k='B' AND code='甲'"),
        0
    );
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM entries WHERE k='B' AND code='乙' AND closing=220000"
        ),
        1
    );
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM entries WHERE k='H' AND closing=220000"
        ),
        1
    );
    assert_eq!(scalar(&c, "SELECT count(*) FROM entries WHERE k='H'"), 1);
}

#[test]
fn 复审_明确作废与未知状态不计入已记账() {
    let mut c = fresh();
    let mut j = journal(202601, 10);
    for state in [
        "已作废",
        "作废凭证",
        "未过账（补单）",
        "作废，已记账",
        "流程待定",
    ] {
        let mut row = j.rows[1].clone();
        row[5] = state.into();
        row[12] = state.into();
        j.rows.push(row);
    }
    j.rows[1][12] = "未作废，已记账".into();
    save(&mut c, vec![j]);
    assert_eq!(
        scalar(&c, "SELECT sum(dr) FROM entries WHERE k='J'"),
        100000
    );
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM issues WHERE item='状态排除'"),
        5
    );
    assert_eq!(importer::raw(&c, 1).unwrap().0.rows.len(), 8);
}

#[test]
fn 复审_同月日期不同会计期间不合并与仅年度独立索引() {
    let mut c = fresh();
    let mut j = journal(202601, 10);
    let mut other = journal(202602, 20);
    for row in &mut other.rows[1..] {
        row[3] = "2026-01-01".into();
    }
    j.rows.extend(other.rows.into_iter().skip(1));
    save(
        &mut c,
        vec![
            j,
            sheet(
                "2026年序时账",
                "凭证号,科目编码,借方,贷方\n记1,A,50,0\n记1,B,0,50",
            ),
        ],
    );
    assert_eq!(
        scalar(&c, "SELECT count(DISTINCT v) FROM entries WHERE p=202601"),
        2
    );
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM entries WHERE p=202601 AND v LIKE '%202602%'"
        ),
        2
    );
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM entries WHERE rawp='2026' AND p=0 AND firstp=0"
        ),
        2
    );
    assert_eq!(scalar(&c, "SELECT count(*) FROM flows WHERE p=202612"), 0);
}

#[test]
fn 复审_单表解析错误存档() {
    let mut c = fresh();
    let mut bad = journal(202602, 10);
    bad.rows[1][9] = "无法入账".into();
    save(&mut c, vec![journal(202601, 20), bad]);
    let (s, card) = importer::raw(&c, 2).unwrap();
    assert!(card.error.contains("第 2 行") && card.error.contains("无法入账"));
    assert_eq!(s.rows[1][9], "无法入账");
}

#[test]
fn 原账_来源列只取一致区间且期间列优先() {
    let mut c = fresh();
    let mut s = balance("2026年_002025061234_科目余额表.xlsx", 10);
    for name in [
        "源文件",
        "账套002025061234_2026.1-11.xlsx",
        "账套002025061234_2026.1-11.xlsx",
    ] {
        let mut row = vec![String::new(); 10];
        row[9] = name.into();
        s.trace.push(row);
    }
    let b = preview(&mut c, vec![s, journal(202603, 10)]);
    assert_eq!(b.cards[0].period, "202611");
    assert!(b.cards[0].matched.contains("源文件"));
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM stage WHERE firstp=202601 AND p=202611"
        ),
        3
    );
    let mut s = b.sheets.into_iter().next().unwrap();
    s.trace[2][9] = "2026.1-9.xlsx".into();
    let b = preview(&mut c, vec![s]);
    assert_eq!(b.cards[0].period, "2026");
    let b = preview(
        &mut c,
        vec![sheet(
            "2026年余额",
            "期间,科目编码,期初余额,期末余额\n2026.3-11,A1,3,9",
        )],
    );
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM stage WHERE firstp=202603 AND p=202611 AND opening=30000"
        ),
        1
    );
    assert!(b.cards[0].error.is_empty());
}

#[test]
fn 原账_同号跨页凭证与重复来源分开() {
    let mut c = fresh();
    let mut left = journal(202601, 10);
    let mut right = journal(202601, 10);
    left.rows.remove(2);
    right.rows.remove(1);
    right.file = "续表".into();
    let b = preview(&mut c, vec![left, right]);
    assert_eq!(b.summary["duplicates"], serde_json::json!([]));
    b.commit(&mut c, "更新").unwrap();
    assert_eq!(
        scalar(&c, "SELECT count(DISTINCT src) FROM entries WHERE k='J'"),
        2
    );
    let b = preview(
        &mut c,
        vec![
            journal(202601, 20),
            journal(202601, 20),
            bal(202601, 50),
            bal(202601, 60),
        ],
    );
    assert_eq!(b.summary["duplicates"].as_array().unwrap().len(), 3);
    assert!(b.summary["duplicates"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r[0] == "J" && r[4] == "相同版本仅计一次"));
    b.commit(&mut c, "更新").unwrap();
    assert_eq!(
        scalar(&c, "SELECT sum(dr) FROM entries WHERE k='J'"),
        200000
    );
    assert_eq!(scalar(&c, "SELECT count(*) FROM entries WHERE k='B'"), 0);
    assert_eq!(scalar(&c, "SELECT count(*) FROM sources"), 6);
}

#[test]
fn 原账_改摘要保留余额且报表制度不阻碍查账() {
    let mut c = fresh();
    save(&mut c, vec![journal(202601, 10), bal(202601, 10)]);
    let mut j = journal(202601, 10);
    j.rows[1][8] = "仅摘要变化".into();
    let b = preview(&mut c, vec![j]);
    db::put(&c, "制度:2026", "小企业会计准则").unwrap();
    b.commit_with_rules(&mut c, "更新", &Default::default(), &[], false)
        .unwrap();
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM entries WHERE k='B' AND cover=202601 AND opening=0"
        ),
        2
    );
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM entries WHERE memo='仅摘要变化'"),
        1
    );
}

#[test]
fn 原账_隐藏与专用表可指定且其他表正常读取() {
    let file = path("xlsx");
    let mut wb = rust_xlsxwriter::Workbook::new();
    for name in ["读表结果", "原始辅助余额", "余额表"] {
        let s = wb.add_worksheet();
        s.set_name(name).unwrap();
        s.write_row(0, 0, ["科目编码", "期末余额"]).unwrap();
        s.write_row(1, 0, [name, "12"]).unwrap();
        if name == "原始辅助余额" {
            s.set_hidden(true);
        }
    }
    wb.save(&file).unwrap();
    let mut c = fresh();
    let mut b = preview(&mut c, read(&file).unwrap());
    assert_eq!(b.cards.iter().filter(|s| !s.kind.is_empty()).count(), 1);
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM stage WHERE code='余额表'"),
        1
    );
    for card in &mut b.cards {
        card.kind = "B".into();
    }
    b.preview(&mut c).unwrap();
    assert_eq!(scalar(&c, "SELECT count(*) FROM stage WHERE k='B'"), 3);
}

#[test]
fn 原账_长主体编码不可截月且年度与无期间分开() {
    let mut c = fresh();
    let mut b = Batch::new(
        &c,
        vec![
            balance("2026年_002025061234_科目余额表.xlsx", 10),
            balance("002025061234_余额表.xlsx", 20),
            journal(202603, 10),
        ],
    )
    .unwrap();
    b.preview(&mut c).unwrap();
    assert_eq!(b.cards[0].period, "2026");
    assert_eq!(b.cards[1].period, "");
    b.commit(&mut c, "更新").unwrap();
    assert_eq!(scalar(&c, "SELECT count(*) FROM entries WHERE k='B' AND rawp='2026' AND p=202612 AND firstp=202601"), 3);
    assert_eq!(scalar(&c, "SELECT count(*) FROM entries WHERE k='B' AND rawp LIKE '无期间:%' AND p=0 AND firstp=0"), 3);
}

#[test]
fn 原账_明确状态逐行处理与空账保护() {
    let mut c = fresh();
    let mut j = journal(202601, 10);
    j.rows[1][12] = "作废".into();
    j.rows[2][12] = "非草稿".into();
    save(&mut c, vec![j]);
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM entries WHERE k='J' AND cr=100000"),
        1
    );
    let mut j = journal(202601, 20);
    for row in &mut j.rows[1..] {
        row[12] = "未记账".into();
    }
    let b = preview(&mut c, vec![j]);
    assert_eq!(b.summary["protected"][0][2], "1");
    b.commit(&mut c, "更新").unwrap();
    assert_eq!(scalar(&c, "SELECT sum(cr) FROM entries"), 100000);
    assert_eq!(scalar(&c, "SELECT count(*) FROM sources"), 2);
}

#[test]
fn 原账_不填凭证号双空金额与单表错误() {
    let mut c = fresh();
    let mut j = journal(202601, 10);
    j.rows[1][5].clear();
    j.rows[1][9].clear();
    j.rows[2][3] = "2025-12-31".into();
    let mut bad = journal(202602, 20);
    bad.rows[1][9] = "金额有误".into();
    let b = preview(&mut c, vec![j, bad]);
    assert!(b.cards[1].error.contains("第 2 行"));
    b.commit_with_rules(&mut c, "更新", &Default::default(), &[], false)
        .unwrap();
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM entries WHERE no='' AND dr IS NULL AND cr IS NULL"
        ),
        1
    );
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM entries WHERE p=202512 AND day='2025-12-31'"
        ),
        1
    );
    assert_eq!(scalar(&c, "SELECT count(*) FROM sources"), 2);
}

#[test]
fn 隐藏表默认跳过且可指定() {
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
    assert_eq!(sheets.len(), 3);
    assert!(sheets[1].optional && sheets[2].optional);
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
    let sheets = read(&file).unwrap();
    assert_eq!(sheets.len(), 1);
    assert!(sheets[0].optional && sheets[0].notice.contains("隐藏"));
}

#[test]
fn 十二月单月与全年含调整期分开核对() {
    let mut c = fresh();
    let b = preview(
        &mut c,
        vec![
            balance("2025年12月余额（不含调整）", 50),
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
fn 只填年份允许导入且不生成虚构月份() {
    let mut c = fresh();
    let mut b = Batch::new(&c, vec![balance("2025年", 10), balance("2026年", 20)]).unwrap();
    b.cards[0].period = "2025".into();
    b.preview(&mut c).unwrap();
    assert_eq!(b.cards[0].period, "2025");
    assert_eq!(b.cards[1].period, "2026");
    b.commit(&mut c, "更新").unwrap();
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM entries WHERE length(rawp)=4"),
        6
    );
}

#[test]
fn 借贷总数相同但科目冲突不配期() {
    let mut c = fresh();
    let mut s = balance("2025年", 10);
    s.rows[2][0] = "002".into();
    s.rows[3][0] = "001".into();
    let mut b = Batch::new(&c, vec![s, journal(202501, 10)]).unwrap();
    b.preview(&mut c).unwrap();
    assert_eq!(b.cards[0].period, "2025");
    assert_eq!(
        scalar(&c, "SELECT dr FROM stage WHERE k='B' AND code='002'"),
        100000
    );
}

#[test]
fn 空日期列和作废凭证不改变原表年度() {
    let mut c = fresh();
    let mut s = balance("2025年", 10);
    s.rows[0].push("日期".into());
    let mut void = journal(202503, 10);
    void.rows[1][12] = "作废".into();
    let b = preview(&mut c, vec![s, journal(202501, 10), void]);
    assert_eq!(b.cards[0].period, "2025");
    assert_eq!(b.cards[0].kind, "B");
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM stage WHERE k='J' AND p=202503"),
        1
    );
}

#[test]
fn 跨批不猜月份且人工填写保留原依据() {
    let mut c = fresh();
    save(&mut c, vec![journal(202501, 10)]);
    let mut b = preview(&mut c, vec![balance("2025-余额", 30), journal(202502, 20)]);
    assert_eq!(b.cards[0].period, "2025");
    assert!(!b.cards[0].cumulative);
    b.cards[1].kind.clear();
    b.preview(&mut c).unwrap();
    assert!(b.cards[0].matched.contains("2025"));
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
    assert_eq!(b.cards[0].period, "2026");
    let mut b = Batch::new(&c, vec![balance("2026年余额", 0), journal(202601, 0)]).unwrap();
    b.preview(&mut c).unwrap();
    assert_eq!(b.cards[0].period, "2026");
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM stage WHERE k='B' AND dr=0 AND cr=0"
        ),
        3
    );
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
fn 无年份即使跨批金额唯一也不猜测() {
    let mut c = fresh();
    save(&mut c, vec![journal(202501, 10)]);
    let b = preview(&mut c, vec![balance("科目余额表", 20), journal(202601, 20)]);
    assert!(b.cards[0].period.is_empty());
    let mut b = Batch::new(&c, vec![balance("科目余额表", 10), journal(202601, 10)]).unwrap();
    b.preview(&mut c).unwrap();
    assert!(b.cards[0].period.is_empty());
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM stage WHERE k='B' AND p=0"),
        3
    );
}

#[test]
fn 全年与一季度同批只看原始期间() {
    let mut c = fresh();
    let mut sheets = vec![
        balance("2025年_科目余额表.xlsx", 120),
        balance("2026.1-3_余额表.xlsx", 30),
    ];
    sheets.extend((1..=12).map(|m| journal(202500 + m, 10)));
    sheets.extend((1..=3).map(|m| journal(202600 + m, 10)));
    let b = preview(&mut c, sheets);
    assert_eq!(b.cards[0].period, "2025");
    assert_eq!(b.cards[1].period, "202603");
    assert!(!b.cards[0].cumulative && b.cards[1].cumulative);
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
        s.sheet = "2025年6月余额表".into();
        sheets.push(s);
        let b = preview(&mut c, sheets);
        let card = b.cards.last().unwrap();
        assert_eq!(card.period, "202506");
        assert!(!card.cumulative);
    }
}

#[test]
fn 辅助账和主账不互相推定调整覆盖范围() {
    let mut c = fresh();
    let mut s = balance("辅助余额表", 30);
    s.rows.insert(0, vec!["2025年度".into()]);
    let mut v = journal(202503, 30);
    v.file = "辅助明细账".into();
    let b = preview(&mut c, vec![s, v, journal(202503, 80)]);
    assert_eq!(b.cards[0].period, "2025");
    let b = preview(
        &mut c,
        vec![
            balance("2025年余额", 65),
            journal(202501, 10),
            journal(202512, 50),
            journal(202513, 5),
        ],
    );
    assert_eq!(b.cards[0].period, "2025");
    assert!(!b.cards[0].cumulative);
    assert_eq!(b.cards[0].cover, "");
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
        b.preview(&mut c).unwrap();
        assert_eq!(b.cards[0].period, "2025", "{msg}");
        assert_eq!(
            scalar(&c, "SELECT count(*) FROM stage WHERE rawp='2025'"),
            3
        );
    }
}

#[test]
fn 缺期间和超长金额不带英文错误() {
    let mut c = fresh();
    let mut b = Batch::new(&c, vec![balance("余额表", 10)]).unwrap();
    b.preview(&mut c).unwrap();
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM stage WHERE firstp=0 AND p=0"),
        3
    );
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
    assert_eq!(b.cards[0].period, "2026");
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
    assert_eq!(b.cards[0].period, "2026");
    assert_eq!(
        scalar(
            &c,
            "SELECT sum(dr) FROM stage WHERE k='B' AND code='001' AND memo='按原表辅助明细汇总'"
        ),
        300000
    );
}

#[test]
fn 同码辅助不能掩盖科目发生额差异() {
    let mut c = fresh();
    let mut s = 混合余额表();
    s.rows[1][2] = "0".into();
    let mut b = Batch::new(&c, vec![s, journal(202601, 30)]).unwrap();
    b.preview(&mut c).unwrap();
    assert_eq!(b.cards[0].period, "2026");
    assert_eq!(
        scalar(&c, "SELECT dr FROM stage WHERE k='B' AND code='001'"),
        0
    );
    assert_eq!(
        scalar(&c, "SELECT sum(dr) FROM stage WHERE k='H' AND code='001'"),
        300000
    );
}

#[test]
fn 独立辅助余额表不按明细账推月份() {
    let mut c = fresh();
    let s = sheet(
        "2026年_辅助余额表.xlsx",
        "科目编码,科目名称,借方发生额,贷方发生额,客户\n001,应收,10,0,甲\n,,20,0,乙\n002,收入,0,30,丙",
    );
    let mut j = journal(202603, 30);
    j.file = "辅助明细账".into();
    let b = preview(&mut c, vec![s, j]);
    assert_eq!(b.cards[0].period, "2026");
    assert!(!b.cards[0].cumulative);
    assert_eq!(scalar(&c, "SELECT count(*) FROM stage WHERE k='H'"), 3);
}
