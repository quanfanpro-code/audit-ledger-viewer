use super::*;

// 账龄接入的行为测试：导账清空、设置变更清空、CLI 参数白名单与只读链路。

fn 临时账套(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "账龄接入-{tag}-{}-{}.auditbook",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

fn 账表(name: &str, body: &str) -> read::Sheet {
    read::Sheet {
        file: name.into(),
        sheet: "表一".into(),
        rows: body
            .lines()
            .map(|l| l.split(',').map(String::from).collect())
            .collect(),
        ..Default::default()
    }
}

fn 账龄行数(c: &Connection) -> i64 {
    if !c.table_exists(None, "analysis_results").unwrap() {
        return 0;
    }
    c.query_row(
        "SELECT count(*) FROM analysis_results WHERE kind='账龄'",
        [],
        |r| r.get(0),
    )
    .unwrap()
}

fn 真实计算(s: &mut Session, job: &Desk) -> String {
    s.act(
        "agingSettings",
        json!({
            "startDate":"2026-01-01",
            "cutoffDate":"2026-12-31",
            "limitsDays":[365,1095],
            "includeBills":false
        }),
        job,
    )
    .unwrap();
    let out = s.act("agingCalculate", json!({}), job).unwrap();
    assert_eq!(out["saved"], true, "{out}");
    out["resultId"].as_str().unwrap().to_owned()
}

// 建一套最小应收账：2026 年余额表＋6 月序时账，客户甲 60、乙 40 两户应收。
fn 建账导入应收(tag: &str) -> PathBuf {
    let path = 临时账套(tag);
    let mut c = db::open(&path).unwrap();
    let mut b = Batch::new(
        &c,
        vec![
            账表(
                "余额.csv",
                "科目编码,期初余额,累计借方,累计贷方,期末余额\n1122,0,100,0,100\n6001,0,0,100,-100",
            ),
            账表(
                "序时账.csv",
                "公司,账簿,期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户\n\
                 甲,主,202606,2026-06-01,记,1,1122,应收账款,销售甲,60,,甲\n\
                 甲,主,202606,2026-06-01,记,1,1122,应收账款,销售乙,40,,乙\n\
                 甲,主,202606,2026-06-01,记,1,6001,主营业务收入,销售,,100,",
            ),
        ],
    )
    .unwrap();
    b.cards[0].year = "2026".into();
    b.preview(&mut c).unwrap();
    b.commit(&mut c, "更新").unwrap();
    drop(c);
    path
}

// 方案 3.3：导账成功无论同数、新旧年度均清空全部账龄记录，回滚不清。
// 通用清理只按期间范围删除：追加更晚期间时旧截止期的账龄会被原样保留并
// 更新历史编号，这正是方案要求单独清除的原因，因此用 202606 追加 202512 结果。
#[test]
fn 导账成功清空账龄失败回滚保留() {
    let path = 临时账套("导入");
    let mut c = db::open(&path).unwrap();
    let body = "公司,账簿,期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户\n\
        甲,主,202606,2026-06-01,记,1,1122,应收账款,销售,100,,甲\n\
        甲,主,202606,2026-06-01,记,1,6001,主营业务收入,销售,,100,";
    db::saved::write(&c, "账龄", "截止20251231", "1", 202512, &json!({"sum":"100.00"}))
        .unwrap();
    assert_eq!(账龄行数(&c), 1);
    let mut batch = Batch::new(&c, vec![账表("序时账.csv", body)]).unwrap();
    batch.preview(&mut c).unwrap();
    // 仅预览、尚未提交（相当于取消导入）时不得清掉原有效结果。
    assert_eq!(账龄行数(&c), 1, "预览或取消导入不得清空原账龄结果");
    batch.commit(&mut c, "更新").unwrap();
    assert_eq!(账龄行数(&c), 0, "成功导入必须清空账龄结果");

    // 追加以后年度：成功导入同样必须清空，不能只按旧期间范围保留。
    db::saved::write(&c, "账龄", "截止20261231", "1", 202612, &json!({"sum":"80.00"}))
        .unwrap();
    let body2027 = body.replace("202606", "202701").replace("2026-06-01", "2027-01-05");
    let mut later = Batch::new(&c, vec![账表("序时账2027.csv", &body2027)]).unwrap();
    later.preview(&mut c).unwrap();
    later.commit(&mut c, "补新").unwrap();
    assert_eq!(账龄行数(&c), 0, "追加以后年度成功后必须清空账龄结果");

    // 失败回滚：提交事务内报错时，原有账龄结果必须保留。
    db::saved::write(&c, "账龄", "截止20261231", "1", 202612, &json!({"sum":"50.00"}))
        .unwrap();
    let mut batch = Batch::new(&c, vec![账表("序时账2.csv", body)]).unwrap();
    batch.preview(&mut c).unwrap();
    let mut rules = std::collections::BTreeMap::new();
    rules.insert("9999".to_string(), "客户".to_string());
    assert!(batch
        .commit_with_rules(&mut c, "更新", &rules, &[], true)
        .is_err());
    assert_eq!(账龄行数(&c), 1, "导入失败回滚不得清掉原账龄结果");

    // 重新导入相同数字也按成功导入处理：清空，不留旧结果。
    let mut batch = Batch::new(&c, vec![账表("序时账3.csv", body)]).unwrap();
    batch.preview(&mut c).unwrap();
    batch.commit(&mut c, "更新").unwrap();
    assert_eq!(账龄行数(&c), 0, "相同数据重新导入成功后同样清空");
}

// 方案 3.3：影响分户身份的主维度变更在原设置成功后清空账龄，无关设置不清空。
#[test]
fn 主维度变更清空账龄无关设置保留() {
    let path = 建账导入应收("设置");
    let mut s = Session {
        path: path.clone(),
        db: Some(db::open(&path).unwrap()),
        ..Default::default()
    };
    let job = Desk::default();
    // 真实合成账：应收账款 1122 有客户辅助维度数据，先算出真实结果做前提。
    真实计算(&mut s, &job);
    let before = 账龄行数(s.db.as_ref().unwrap());
    assert!(before > 0, "须先有真实账龄结果");
    // 无 key 的显示偏好类设置、单位等不参与依据判断。
    s.act("config", json!({"单位":"乙"}), &job).unwrap();
    assert_eq!(账龄行数(s.db.as_ref().unwrap()), before);
    // 保存失败（单位为空）时同样不清空。
    assert!(s
        .act("config", json!({"key":"1122","rule":"客户","单位":""}), &job)
        .is_err());
    assert_eq!(账龄行数(s.db.as_ref().unwrap()), before);
    // 无关科目（6001 无辅助维度数据）的主维度变更不影响账龄取数。
    s.act("config", json!({"key":"6001","rule":"客户"}), &job).unwrap();
    assert_eq!(账龄行数(s.db.as_ref().unwrap()), before);
    // 相关科目主维度真实变化：原设置成功后在事务内清空。
    s.act("config", json!({"key":"1122","rule":"客户"}), &job).unwrap();
    assert_eq!(账龄行数(s.db.as_ref().unwrap()), 0);
    // 相同值重复保存不清空；再次实际变更则清空。
    真实计算(&mut s, &job);
    let again = 账龄行数(s.db.as_ref().unwrap());
    assert!(again > 0);
    s.act("config", json!({"key":"1122","rule":"客户"}), &job).unwrap();
    assert_eq!(账龄行数(s.db.as_ref().unwrap()), again, "同值重复保存不得清空");
    s.act("config", json!({"key":"1122","rule":""}), &job).unwrap();
    assert_eq!(账龄行数(s.db.as_ref().unwrap()), 0, "相关主维度改变须清空");
}

// 方案 3.3：归并保存入口失败时不清空；该入口的正常路径依赖凭证数据，
// 失败负例已足够证明清空动作挂接在成功之后。
#[test]
fn 归并入口失败不清空账龄() {
    let path = 临时账套("归并");
    let mut s = Session {
        db: Some(db::open(&path).unwrap()),
        ..Default::default()
    };
    let job = Desk::default();
    db::saved::write(
        s.db.as_ref().unwrap(),
        "账龄",
        "截止20251231",
        "1",
        202512,
        &json!({}),
    )
    .unwrap();
    // 缺少必要参数必然失败，不得影响已保存结果。
    assert!(s.act("manual", json!({}), &job).is_err());
    assert_eq!(账龄行数(s.db.as_ref().unwrap()), 1);
}

// 方案 6.2/6.3：CLI 账龄操作的字段白名单、视图枚举、日期格式与试算可用性负例。
#[test]
fn cli账龄参数白名单与负例() {
    let session = Session::default();
    let 无试算 = cli::StepState::default();
    let mut 有试算 = cli::StepState::default();
    有试算.aging_trial = Some(Arc::new(crate::aging::Calculated {
        start_date: "2026-01-01".into(),
        cutoff_dates: vec!["2026-12-31".into()],
        limits_days: vec![],
        include_bills: false,
        scope: vec![],
        opening_source: "默认起算".into(),
        result_id: "trial".into(),
        basis: "test".into(),
        base_result_id: None,
        allocations: vec![],
        deps: Default::default(),
        sections: vec![],
    }));
    let prep = |state: &cli::StepState, a: Value| {
        cli::prepare_step(&session, state, "aging", a)
    };
    // 缺少 view、视图枚举外、未知字段一律拒绝。
    assert!(prep(&无试算, json!({})).is_err());
    assert!(prep(&无试算, json!({"view":"未知"})).is_err());
    assert!(prep(&无试算, json!({"view":"status","unknown":1})).is_err());
    // 试算来源必须来自同一请求内已完成的 agingTrial。
    assert!(prep(&无试算, json!({"view":"status","source":"trial"})).is_err());
    // 日期必须为 YYYY-MM-DD 且有效。
    for bad in ["2026-13-01", "2026-1-1", "20260101", "2026-02-30", ""] {
        assert!(
            prep(&无试算, json!({"view":"status","cutoffDate":bad})).is_err(),
            "{bad}"
        );
    }
    // 分页、方向、取全与天数筛选的类型约束。
    for bad in [
        json!({"view":"status","index":-1}),
        json!({"view":"status","index":"0"}),
        json!({"view":"status","full":"yes"}),
        json!({"view":"parties","side":"上下"}),
        json!({"view":"parties","olderThanDays":-5}),
        json!({"view":"parties","resultId":5}),
    ] {
        assert!(prep(&无试算, bad.clone()).is_err(), "{bad}");
    }
    // 合法请求原样通过，来源与默认值不被改写。
    let ok = prep(&无试算, json!({"view":"status"})).unwrap();
    assert_eq!(ok["view"], "status");
    let trial = prep(&有试算, json!({"view":"parties","source":"trial","index":0})).unwrap();
    assert_eq!(trial["source"], "trial");
    let saved = prep(&有试算, json!({"view":"parties","source":"saved"})).unwrap();
    assert_eq!(saved["source"], "saved");

    // 试算：起止日必填、顺序正确、分档严格递增。
    let trial_prep = |a: Value| cli::prepare_step(&session, &无试算, "agingTrial", a);
    assert!(trial_prep(json!({})).is_err());
    assert!(trial_prep(json!({"startDate":"2025-01-01"})).is_err());
    assert!(trial_prep(json!({"cutoffDate":"2026-12-31"})).is_err());
    assert!(trial_prep(json!({"startDate":"2026-12-31","cutoffDate":"2025-01-01"})).is_err());
    assert!(trial_prep(json!({"startDate":"2026-02-30","cutoffDate":"2026-12-31"})).is_err());
    for bad in [
        json!([365, 365]),
        json!([730, 365]),
        json!([365.5]),
        json!([0]),
        json!("365"),
    ] {
        assert!(
            trial_prep(
                json!({"startDate":"2025-01-01","cutoffDate":"2026-12-31","limitsDays":bad.clone()})
            )
            .is_err(),
            "{bad}"
        );
    }
    assert!(trial_prep(
        json!({"startDate":"2025-01-01","cutoffDate":"2026-12-31","limitsDays":[365,730,1095]})
    )
    .is_ok());
    assert!(trial_prep(json!({"startDate":"2025-01-01","cutoffDate":"2026-12-31"})).is_ok());

    // 桌面专用操作不得进入只读查账通道。
    for op in ["agingCalculate", "agingSettings", "agingReview", "agingImport", "agingTemplate"] {
        let err = cli::prepare_step(&session, &无试算, op, json!({}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("不允许"), "{op}: {err}");
    }
}

// 未使用过账龄的账套导入继续走原路径：不建账龄结果表、不产生账龄相关写入。
#[test]
fn 未用过账龄导入不建表且原路径成功() {
    let path = 临时账套("未用账龄");
    let mut c = db::open(&path).unwrap();
    let body = "公司,账簿,期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户\n\
        甲,主,202606,2026-06-01,记,1,1001,银行存款,收款,100,,\n\
        甲,主,202606,2026-06-01,记,1,6001,主营业务收入,销售,,100,";
    let mut batch = Batch::new(&c, vec![账表("序时账.csv", body)]).unwrap();
    batch.preview(&mut c).unwrap();
    batch.commit(&mut c, "更新").unwrap();
    let n: i64 = c
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='analysis_results'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 0, "未用过账龄的账套导入不得创建账龄结果表");
}

// 偏好、归并与搬家：只有实际影响账龄取数的有效归并才清结果；无关偏好、失败保存、
// 另存改名（路径变化）都不得误伤有效结果。
#[test]
fn 归并偏好保存按实际依据清理且搬家不误伤() {
    let path = 建账导入应收("归并偏好");
    let mut s = Session {
        path: path.clone(),
        db: Some(db::open(&path).unwrap()),
        ..Default::default()
    };
    let job = Desk::default();
    真实计算(&mut s, &job);
    let base_rows = 账龄行数(s.db.as_ref().unwrap());
    assert!(base_rows > 0);
    // 无关显示偏好保存成功且不清空。
    let p1 = s
        .act(
            "analysisPrefs",
            json!({"save":true,"baseRev":0,"主题":"浅色","字号":"14"}),
            &job,
        )
        .unwrap();
    assert_eq!(p1["baseRev"], 1, "{p1}");
    assert!(p1.get("agingWarning").is_none(), "{p1}");
    assert_eq!(账龄行数(s.db.as_ref().unwrap()), base_rows);
    // 无效归并保存失败，不得清空原结果。
    let bad = s.act(
        "analysisPrefs",
        json!({"save":true,"baseRev":1,"aliases":[
            {"year":2026,"type":"客户","name":"不存在","code":"","id":"U1","label":"合并","book":""}
        ]}),
        &job,
    );
    assert!(bad.is_err());
    assert_eq!(账龄行数(s.db.as_ref().unwrap()), base_rows);
    // 有效归并涉及实际账龄客商：保存成功后清空当前结果。
    let p2 = s
        .act(
            "analysisPrefs",
            json!({"save":true,"baseRev":1,"aliases":[
                {"year":2026,"type":"客户","name":"甲","code":"","id":"U1","label":"甲合并","book":""}
            ]}),
            &job,
        )
        .unwrap();
    assert_eq!(p2["baseRev"], 2, "{p2}");
    assert!(p2.get("agingWarning").is_none(), "{p2}");
    assert_eq!(账龄行数(s.db.as_ref().unwrap()), 0, "影响账龄客商的有效归并须清空结果");
    assert_eq!(
        s.act("aging", json!({"view":"status"}), &job).unwrap()["state"],
        "not_calculated"
    );
    // 重新计算后把账套文件另存到新路径（搬家）：依据只按实际数据，不应失效。
    真实计算(&mut s, &job);
    let rid = s.act("aging", json!({"view":"status"}), &job).unwrap()["resultId"]
        .as_str()
        .unwrap()
        .to_owned();
    s.db
        .as_ref()
        .unwrap()
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .unwrap();
    drop(s);
    let moved = 临时账套("搬家");
    std::fs::copy(&path, &moved).unwrap();
    let mut moved_session = Session {
        path: moved.clone(),
        db: Some(db::open(&moved).unwrap()),
        ..Default::default()
    };
    let st = moved_session
        .act("aging", json!({"view":"status"}), &job)
        .unwrap();
    assert_eq!(st["state"], "ready", "搬家改名不得使有效结果失效：{st}");
    assert_eq!(st["resultId"], rid.as_str());
}

// 设置保存遇账龄清理异常：原设置与偏好仍保存成功并单独告警，残留旧结果始终拒读，
// 故障解除后的下一次可写机会清掉残留。
#[test]
fn 清理异常独立告警残留拒读且下次可写清理() {
    let path = 建账导入应收("清理异常");
    let mut s = Session {
        path: path.clone(),
        db: Some(db::open(&path).unwrap()),
        ..Default::default()
    };
    let job = Desk::default();
    真实计算(&mut s, &job);
    let rows = 账龄行数(s.db.as_ref().unwrap());
    assert!(rows > 0);
    s.db
        .as_ref()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail_aging_delete BEFORE DELETE ON analysis_results
             WHEN old.kind='账龄' BEGIN SELECT RAISE(ABORT,'模拟清理失败'); END;",
        )
        .unwrap();
    let summary = s
        .act("config", json!({"key":"1122","rule":"客户"}), &job)
        .unwrap();
    assert!(
        summary["agingWarning"]
            .as_str()
            .is_some_and(|w| w.contains("清理异常")),
        "{summary}"
    );
    assert_eq!(
        db::setting(s.db.as_ref().unwrap(), "rule:1122").unwrap(),
        "客户",
        "主维度原设置必须保存成功"
    );
    assert_eq!(账龄行数(s.db.as_ref().unwrap()), rows, "清理失败不得回滚原设置或删行");
    let err = s
        .act("aging", json!({"view":"status"}), &job)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("不符") || err.contains("重新计算") || err.contains("清理"),
        "{err}"
    );
    // 偏好保存同样成功并单独告警；残留仍拒读。
    let out = s
        .act(
            "analysisPrefs",
            json!({"save":true,"baseRev":0,"其他偏好":"x"}),
            &job,
        )
        .unwrap();
    assert!(out["agingWarning"].as_str().is_some(), "{out}");
    assert_eq!(out["baseRev"], 1, "{out}");
    assert_eq!(账龄行数(s.db.as_ref().unwrap()), rows);
    assert!(s.act("aging", json!({"view":"status"}), &job).is_err());
    // 故障解除：下一次保存成功并清掉不可读残留，不再告警。
    s.db
        .as_ref()
        .unwrap()
        .execute_batch("DROP TRIGGER fail_aging_delete")
        .unwrap();
    let out = s
        .act(
            "analysisPrefs",
            json!({"save":true,"baseRev":1,"其他偏好":"y"}),
            &job,
        )
        .unwrap();
    assert!(out.get("agingWarning").is_none(), "{out}");
    assert_eq!(out["baseRev"], 2, "{out}");
    assert_eq!(账龄行数(s.db.as_ref().unwrap()), 0, "下次可写机会须清掉残留");
    assert_eq!(
        s.act("aging", json!({"view":"status"}), &job).unwrap()["state"],
        "not_calculated"
    );
}

// 导入成功但账龄清理异常：导入仍成功且带独立告警，残留旧结果按历史不符拒读，
// 故障解除后下一次成功导入清掉残留。
#[test]
fn 导入清理异常告警且残留拒读() {
    let path = 建账导入应收("导入异常");
    let mut s = Session {
        path: path.clone(),
        db: Some(db::open(&path).unwrap()),
        ..Default::default()
    };
    let job = Desk::default();
    真实计算(&mut s, &job);
    let mut c = s.db.take().unwrap();
    let rows = 账龄行数(&c);
    assert!(rows > 0);
    let history_before: i64 = c
        .query_row("SELECT coalesce(max(id),0) FROM history", [], |r| r.get(0))
        .unwrap();
    c.execute_batch(
        "CREATE TRIGGER fail_import_aging BEFORE DELETE ON analysis_results
         WHEN old.kind='账龄' BEGIN SELECT RAISE(ABORT,'模拟导入清理失败'); END;",
    )
    .unwrap();
    let body = "公司,账簿,期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户\n\
        甲,主,202606,2026-06-01,记,1,1122,应收账款,销售,100,,甲\n\
        甲,主,202606,2026-06-01,记,1,6001,主营业务收入,销售,,100,";
    let mut batch = Batch::new(&c, vec![账表("序时账2.csv", body)]).unwrap();
    batch.preview(&mut c).unwrap();
    let result = batch.commit(&mut c, "更新").unwrap();
    assert!(result["agingWarning"].as_str().is_some(), "{result}");
    let history_after: i64 = c
        .query_row("SELECT coalesce(max(id),0) FROM history", [], |r| r.get(0))
        .unwrap();
    assert!(history_after > history_before, "导入必须正常成功提交");
    assert_eq!(账龄行数(&c), rows);
    let err = crate::aging::query(&c, &json!({"view":"status"}))
        .unwrap_err()
        .to_string();
    assert!(err.contains("不符") || err.contains("重新计算"), "{err}");
    c.execute_batch("DROP TRIGGER fail_import_aging").unwrap();
    let mut again = Batch::new(&c, vec![账表("序时账3.csv", body)]).unwrap();
    again.preview(&mut c).unwrap();
    let result = again.commit(&mut c, "更新").unwrap();
    assert!(result.get("agingWarning").is_none(), "{result}");
    assert_eq!(账龄行数(&c), 0, "下一次成功导入须清掉残留");
    assert_eq!(
        crate::aging::query(&c, &json!({"view":"status"})).unwrap()["state"],
        "not_calculated"
    );
}

fn 桌面任务(path: &PathBuf, revision: u64) -> Desk {
    let desk = Desk::default();
    {
        let mut s = desk.inner.lock().unwrap();
        s.path = path.clone();
        s.db = Some(db::open(path).unwrap());
        s.revision = revision;
    }
    desk
}

// 方案共享风险：账龄任务独立编号（同页签编号不与原任务互杀）、终态释放登记、
// 新任务替换旧任务、切账/重开后的迟到结果不回写，以及计算与发布可协作取消。
#[test]
fn 账龄任务取消隔离登记释放与迟到拒绝() {
    use std::sync::atomic::Ordering::SeqCst;
    let path_a = 建账导入应收("任务A");
    let path_b = 建账导入应收("任务B");
    let desk = 桌面任务(&path_a, 5);

    // 同一个页签编号：取消账龄任务不误停原任务。
    let (orig, n) = desk.export_job(&json!("同号")).unwrap();
    assert_eq!(n, 1);
    let key = aging_job_key(&json!({"jobId":"同号"}));
    assert_eq!(key, "aging:同号");
    let aging = desk.aging_register(&key).unwrap();
    desk.cancel(Some(json!("aging:同号")));
    assert_eq!(aging.load(SeqCst), 1);
    assert_eq!(orig.load(SeqCst), 1, "取消账龄任务不得误停同号原任务");
    {
        let _g = AgingGuard {
            desk: &desk,
            key: key.clone(),
            token: aging.clone(),
        };
    }
    assert!(!desk.aging_jobs.lock().unwrap().contains_key(&key));
    // 同一个页签编号：取消原任务不误停账龄任务。
    let (orig2, n2) = desk.export_job(&json!("同号2")).unwrap();
    assert_eq!(n2, 1);
    let key2 = aging_job_key(&json!({"jobId":"同号2"}));
    let aging2 = desk.aging_register(&key2).unwrap();
    desk.cancel(Some(json!("同号2")));
    assert_eq!(orig2.load(SeqCst), 2);
    assert_eq!(aging2.load(SeqCst), 0, "取消原任务不得误停同号账龄任务");
    {
        let _g = AgingGuard {
            desk: &desk,
            key: key2.clone(),
            token: aging2.clone(),
        };
    }

    // 真实计算成功：发布保存并释放自己的任务登记。
    let req = json!({
        "jobId":"真实任务",
        "startDate":"2026-01-01",
        "cutoffDate":"2026-12-31",
        "limitsDays":[365,1095],
        "includeBills":false
    });
    let saved = aging_calculate_task(&desk, &req).unwrap();
    assert_eq!(saved["saved"], true, "{saved}");
    assert!(
        desk.aging_jobs.lock().unwrap().is_empty(),
        "成功结束须释放任务登记"
    );
    let rid = saved["resultId"].as_str().unwrap().to_owned();
    let st = desk
        .inner
        .lock()
        .unwrap()
        .act("aging", json!({"view":"status"}), &desk)
        .unwrap();
    assert_eq!(st["state"], "ready");
    assert_eq!(st["resultId"], rid.as_str());
    // 真实计算报错：同样释放登记。
    let bad = aging_calculate_task(
        &desk,
        &json!({
            "jobId":"坏任务",
            "startDate":"2026-99-99",
            "cutoffDate":"2026-12-31",
            "limitsDays":[365],
            "includeBills":false
        }),
    );
    assert!(bad.is_err());
    assert!(
        desk.aging_jobs.lock().unwrap().is_empty(),
        "报错结束须释放任务登记"
    );

    // 切账后迟到结果不得写入新账套。
    let a_req = json!({
        "startDate":"2026-01-01",
        "cutoffDate":"2026-12-31",
        "limitsDays":[365,1095],
        "includeBills":false
    });
    let (path, revision, base, conn) = {
        let s = desk.inner.lock().unwrap();
        let db = s.db.as_ref().unwrap();
        let base = crate::aging::store::read_header(db).unwrap().map(|h| h.id);
        let conn = open_read_snapshot(&s.path).unwrap();
        (s.path.clone(), s.revision, base, conn)
    };
    let mut out = crate::aging::calculate_typed_cancellable(&conn, &a_req, &|| false).unwrap();
    drop(conn);
    let key3 = aging_job_key(&json!({"jobId":"迟到"}));
    let token3 = desk.aging_register(&key3).unwrap();
    let _g3 = AgingGuard {
        desk: &desk,
        key: key3.clone(),
        token: token3.clone(),
    };
    {
        let mut s = desk.inner.lock().unwrap();
        s.path = path_b.clone();
        s.db = Some(db::open(&path_b).unwrap());
        s.revision = revision + 1;
    }
    let r = aging_commit_result(
        &desk, &a_req, &key3, &token3, &path, revision, base.clone(), &mut out, &|| false,
    );
    assert!(r.is_err());
    assert!(format!("{:#}", r.unwrap_err()).contains("账套已切换"));
    assert_eq!(
        账龄行数(&db::open(&path_b).unwrap()),
        0,
        "切换账套后迟到结果不得写入新账套"
    );
    // 重开原账（同路径、新会话修订）同样不回写。
    {
        let mut s = desk.inner.lock().unwrap();
        s.path = path_a.clone();
        s.db = Some(db::open(&path_a).unwrap());
        s.revision = revision + 2;
    }
    let r = aging_commit_result(
        &desk, &a_req, &key3, &token3, &path, revision, base, &mut out, &|| false,
    );
    assert!(r.is_err());
    assert!(format!("{:#}", r.unwrap_err()).contains("账套已更新"));
    let st = desk
        .inner
        .lock()
        .unwrap()
        .act("aging", json!({"view":"status"}), &desk)
        .unwrap();
    assert_eq!(st["resultId"], rid.as_str());
    assert_eq!(st["state"], "ready");

    // 同编号重新计算：新任务取消旧任务并取代登记，旧任务迟到提交被拒。
    let key4 = aging_job_key(&json!({"jobId":"重算"}));
    let old = desk.aging_register(&key4).unwrap();
    let new = desk.aging_register(&key4).unwrap();
    let _g4 = AgingGuard {
        desk: &desk,
        key: key4.clone(),
        token: new.clone(),
    };
    assert_eq!(old.load(SeqCst), 1, "新计算须取消旧任务");
    assert!(!desk.aging_current(&key4, &old));
    assert!(desk.aging_current(&key4, &new));
    let r = aging_commit_result(
        &desk,
        &a_req,
        &key4,
        &old,
        &path_a,
        revision + 2,
        None,
        &mut out,
        &|| false,
    );
    assert!(r.is_err());
    assert!(format!("{:#}", r.unwrap_err()).contains("取代"));

    // 计算与发布遇取消标记即协作退出，不产生半份结果。
    let snap = open_read_snapshot(&path_a).unwrap();
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let cancel_second = || calls.fetch_add(1, SeqCst) >= 2;
    let err = crate::aging::calculate_cancellable(&snap, &a_req, &cancel_second)
        .unwrap_err()
        .to_string();
    assert!(err.contains("取消"), "{err}");
    assert!(calls.load(SeqCst) >= 2, "须在计算过程中检查取消");
    drop(snap);
    let mut c_a = db::open(&path_a).unwrap();
    let base_now = crate::aging::store::read_header(&c_a).unwrap().map(|h| h.id);
    let mut req_now = a_req.clone();
    if let Some(b) = &base_now {
        req_now["baseResultId"] = json!(b);
    }
    let err = crate::aging::publish_typed_checked(&mut c_a, &req_now, &mut out, &|| true)
        .unwrap_err()
        .to_string();
    assert!(err.contains("取消"), "{err}");
    assert_eq!(
        crate::aging::store::read_header(&c_a).unwrap().map(|h| h.id),
        base_now,
        "取消发布不得改写现有结果"
    );
}

// 方案 6.2/6.3：CLI 只读链路——状态、临时试算、试算来源查询、saved 仍尚未计算，
// 全程不改账套文件、不为未使用账龄的账套建表。
#[test]
fn cli账龄状态试算与只读保护() {
    let path = 建账导入应收("CLI");
    let before = std::fs::read(&path).unwrap();
    let mut session = cli::open_session(&path).unwrap();
    let desk = Desk::default();
    let mut state = cli::StepState::default();
    let step = |s: &mut Session, st: &mut cli::StepState, v: Value| {
        cli::run_one_step(s, st, &desk, &v)
    };
    // 状态：尚未计算，无结果编号与完成时间。
    let st = step(
        &mut session,
        &mut state,
        json!({"op":"aging","a":{"view":"status"}}),
    );
    assert_eq!(st["ok"], true, "{st}");
    assert_eq!(st["data"]["state"], "not_calculated");
    assert_eq!(st["data"]["resultId"], json!(null));
    // 明确要求的临时试算（只读，不写回）。
    let tr = step(
        &mut session,
        &mut state,
        json!({"op":"agingTrial","a":{"startDate":"2026-01-01","cutoffDate":"2026-12-31","limitsDays":[365,1095],"includeBills":false}}),
    );
    assert_eq!(tr["ok"], true, "{tr}");
    assert!(state.aging_trial.is_some(), "试算结果必须保留在步骤状态");
    // 同一请求内用 trial 来源查单位明细。
    let q = step(
        &mut session,
        &mut state,
        json!({"op":"aging","a":{"source":"trial","view":"parties"}}),
    );
    assert_eq!(q["ok"], true, "{q}");
    let rows = q["data"]["rows"].as_array().expect("应返回明细行");
    assert_eq!(rows.len(), 2, "应收账款有甲、乙两户：{q}");
    let by_unit: std::collections::BTreeMap<&str, &str> = rows
        .iter()
        .map(|r| (r["unit"].as_str().unwrap(), r["closing"].as_str().unwrap()))
        .collect();
    assert_eq!(by_unit.get("甲"), Some(&"60.0000"), "{q}");
    assert_eq!(by_unit.get("乙"), Some(&"40.0000"), "{q}");
    // 合法一档空上限试算：分档保持“不限账龄”一档，不回落默认六档。
    let tr0 = step(
        &mut session,
        &mut state,
        json!({"op":"agingTrial","a":{"startDate":"2026-01-01","cutoffDate":"2026-12-31","limitsDays":[],"includeBills":false}}),
    );
    assert_eq!(tr0["ok"], true, "{tr0}");
    assert_eq!(tr0["data"]["limitsDays"], json!([]));
    let q0 = step(
        &mut session,
        &mut state,
        json!({"op":"aging","a":{"source":"trial","view":"parties"}}),
    );
    assert_eq!(q0["ok"], true, "{q0}");
    assert_eq!(q0["data"]["colKeys"], json!(["unit","dir","closing","band0","opening"]));
    assert!(
        q0["data"]["cols"].as_array().unwrap().iter().any(|v| v == "不限账龄"),
        "空上限应为单档不限账龄：{q0}"
    );
    // 导出不接受内联试算对象，且无同请求试算时拒绝试算导出。
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let inline_path = std::env::temp_dir().join(format!(
        "账龄导出-内联-{}-{stamp}.xlsx",
        std::process::id()
    ));
    let mut empty_state = cli::StepState::default();
    let inline = step(
        &mut session,
        &mut empty_state,
        json!({"op":"export","a":{
            "path": inline_path.to_string_lossy(),
            "aging":{"resultId":"r1","cutoffDate":"2026-12-31","trial":{"resultId":"r1"}}
        }}),
    );
    assert_eq!(inline["ok"], false, "{inline}");
    assert!(
        inline["error"].as_str().unwrap_or("").contains("内联"),
        "{inline}"
    );
    assert!(!inline_path.exists(), "拒绝后不得生成导出文件");
    let no_trial_path = std::env::temp_dir().join(format!(
        "账龄导出-无试算-{}-{stamp}.xlsx",
        std::process::id()
    ));
    let no_trial = step(
        &mut session,
        &mut empty_state,
        json!({"op":"export","a":{
            "path": no_trial_path.to_string_lossy(),
            "aging":{"resultId":"r1","cutoffDate":"2026-12-31","trial":true}
        }}),
    );
    assert_eq!(no_trial["ok"], false, "{no_trial}");
    assert!(
        no_trial["error"].as_str().unwrap_or("").contains("临时试算"),
        "{no_trial}"
    );
    assert!(!no_trial_path.exists(), "无试算拒绝后不得生成导出文件");
    // 已保存结果仍为尚未计算；不带试算来源的查询不得静默换数。
    let st2 = step(
        &mut session,
        &mut state,
        json!({"op":"aging","a":{"view":"status"}}),
    );
    assert_eq!(st2["data"]["state"], "not_calculated");
    drop(session);
    // CLI 全程只读：账套文件字节不变，且没有为账龄建表。
    let after = std::fs::read(&path).unwrap();
    assert_eq!(before, after, "CLI 查询与试算不得改变账套文件");
    let c = db::open(&path).unwrap();
    let n: i64 = c
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='analysis_results'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 0, "未使用账龄的账套不得创建 analysis_results 表");
}

// 真实合成账：含一笔需人工核实的同凭证跨户转移（摘要带“代收”不确定字样，不自动承接）。
fn 建账含待核实(tag: &str) -> PathBuf {
    let path = 临时账套(tag);
    let mut c = db::open(&path).unwrap();
    let mut b = Batch::new(
        &c,
        vec![
            账表(
                "余额.csv",
                "科目编码,期初余额,累计借方,累计贷方,期末余额\n1122,0,160,60,100\n6001,0,0,100,-100",
            ),
            账表(
                "序时账.csv",
                "公司,账簿,期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户\n\
                 甲,主,202606,2026-06-01,记,1,1122,应收账款,销售甲,100,,甲\n\
                 甲,主,202606,2026-06-01,记,1,6001,主营业务收入,销售,,100,\n\
                 甲,主,202606,2026-06-15,记,2,1122,应收账款,往来调户 代收,,60,甲\n\
                 甲,主,202606,2026-06-15,记,2,1122,应收账款,往来调户 代收,60,,乙",
            ),
        ],
    )
    .unwrap();
    b.cards[0].year = "2026".into();
    b.preview(&mut c).unwrap();
    b.commit(&mut c, "更新").unwrap();
    drop(c);
    path
}

// 方案 3.1/3.2：桌面计算发布保存；设置或判断保存同事务清空当前结果，人工记录可回看。
#[test]
fn 桌面账龄发布保存与设置判断清空() {
    let path = 建账含待核实("桌面");
    let mut s = Session {
        path: path.clone(),
        db: Some(db::open(&path).unwrap()),
        ..Default::default()
    };
    let job = Desk::default();
    // 保存计算条件：起止日与分档（账龄输入表独立保存）。
    let out = s
        .act(
            "agingSettings",
            json!({"startDate":"2026-01-01","cutoffDate":"2026-12-31","limitsDays":[365,1095],"includeBills":false}),
            &job,
        )
        .unwrap();
    assert_eq!(out["saved"], true, "{out}");
    // 点击“计算账龄”：发布保存后返回结果编号。
    let calc = s.act("agingCalculate", json!({}), &job).unwrap();
    assert_eq!(calc["saved"], true, "{calc}");
    assert!(calc["resultId"].as_str().is_some(), "{calc}");
    // 关账重开可读：新会话直接读当前结果。
    let mut again = Session {
        path: path.clone(),
        db: Some(db::open(&path).unwrap()),
        ..Default::default()
    };
    let st = again.act("aging", json!({"view":"status"}), &job).unwrap();
    assert_eq!(st["state"], "ready", "{st}");
    assert_eq!(st["resultId"], calc["resultId"]);
    // 修改有效条件：同一事务清空当前结果，切回原条件也不恢复旧数字。
    again
        .act(
            "agingSettings",
            json!({"startDate":"2026-01-01","cutoffDate":"2026-11-30","limitsDays":[365,1095],"includeBills":false}),
            &job,
        )
        .unwrap();
    let st = again.act("aging", json!({"view":"status"}), &job).unwrap();
    assert_eq!(st["state"], "not_calculated");
    // 恢复原条件并重新计算，继续验证真实候选上的判断保存与改判。
    again
        .act(
            "agingSettings",
            json!({"startDate":"2026-01-01","cutoffDate":"2026-12-31","limitsDays":[365,1095],"includeBills":false}),
            &job,
        )
        .unwrap();
    let re = again.act("agingCalculate", json!({}), &job).unwrap();
    assert_eq!(re["saved"], true, "{re}");

    // 伪造不存在的候选编号必须被拒绝，不能凭空登记判断。
    let c = again.db.as_ref().unwrap();
    let ids: Vec<i64> = audit::sets(
        c,
        "SELECT id FROM entries WHERE k='J' AND code='1122' ORDER BY id LIMIT 2",
    )
    .unwrap()
    .into_iter()
    .map(|r| r[0].parse::<i64>().unwrap())
    .collect();
    assert!(ids.len() >= 2);
    let fake = json!({"id":"P1","kind":"转户确认","source_row":ids[0],"target_row":ids[1],"amount":10000,
        "basis":"凭证记-1，2026-06-01","decision":"退回待核实","batch":"","time":"2027-01-01 00:00:00","prior":""});
    let err = again
        .act("agingReview", fake, &job)
        .unwrap_err()
        .to_string();
    assert!(err.contains("不存在"), "{err}");
    assert_eq!(
        again.act("aging", json!({"view":"status"}), &job).unwrap()["state"],
        "ready",
        "无效候选被拒绝时不得清空有效结果"
    );

    // 从真实计算产生的待核实候选中取有效编号，再登记人工判断。
    let rv = again.act("aging", json!({"view":"reviews"}), &job).unwrap();
    let pending = rv["pending"].as_array().expect("应有真实待核实候选");
    assert!(!pending.is_empty(), "{rv}");
    let pid = pending[0]["id"].as_str().unwrap().to_owned();
    assert!(pid.starts_with("凭证:"), "{pid}");
    let review = json!({"id":pid,"decision":"退回待核实","basis":"凭证记2，待核实","cutoffDate":"2026-12-31"});
    again.act("agingReview", review.clone(), &job).unwrap();
    let st = again.act("aging", json!({"view":"status"}), &job).unwrap();
    assert_eq!(st["state"], "not_calculated", "保存判断后必须清空当前结果");
    let rv = again.act("aging", json!({"view":"reviews"}), &job).unwrap();
    let rows = rv["records"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{rv}");
    assert_eq!(rows[0]["decision"], "退回待核实");

    // 重新计算后再改判：判断保存成功即清空计算结果，提示手动重算，改判留痕可回看。
    again.act("agingCalculate", json!({}), &job).unwrap();
    let changed = json!({"id":pid,"decision":"按新款计龄","basis":"附件显示按新款计龄","cutoffDate":"2026-12-31"});
    again.act("agingReview", changed, &job).unwrap();
    let st = again.act("aging", json!({"view":"status"}), &job).unwrap();
    assert_eq!(st["state"], "not_calculated", "改判后必须清空当前结果");
    let rv = again.act("aging", json!({"view":"reviews"}), &job).unwrap();
    let rows = rv["records"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "改判保留原记录");
    assert_eq!(rows[0]["status"], "已改判");
    assert_eq!(rows[1]["decision"], "按新款计龄");
}

// 依据范围：未参与计算的票据与范围外科目，其规则变化或仅存于这些行的客商归并
// 不得误清有效结果；真正纳入计算后，其依赖变化才清空。
#[test]
fn 未参与计算的票据范围外规则与归并不误清有效结果() {
    let path = 临时账套("范围依据");
    let mut c = db::open(&path).unwrap();
    let mut b = Batch::new(
        &c,
        vec![
            账表(
                "余额.csv",
                "科目编码,期初余额,累计借方,累计贷方,期末余额\n1122,0,100,0,100\n1121,0,30,0,30\n9999,0,10,0,10\n6001,0,0,140,-140",
            ),
            账表(
                "序时账.csv",
                "公司,账簿,期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户\n\
                 甲,主,202606,2026-06-01,记,1,1122,应收账款,销售甲,60,,甲\n\
                 甲,主,202606,2026-06-01,记,1,1122,应收账款,销售乙,40,,乙\n\
                 甲,主,202606,2026-06-01,记,1,1121,应收票据,票据收款,30,,票客\n\
                 甲,主,202606,2026-06-01,记,1,9999,范围外科目,范围外,10,,外客\n\
                 甲,主,202606,2026-06-01,记,1,6001,主营业务收入,销售,,140,",
            ),
        ],
    )
    .unwrap();
    b.cards[0].year = "2026".into();
    b.preview(&mut c).unwrap();
    b.commit(&mut c, "更新").unwrap();
    for (code, label) in [("1121", "票据"), ("9999", "范围外")] {
        let n: i64 = c
            .query_row(
                "SELECT count(*) FROM entries WHERE code=?1 AND coalesce(dims,'')!=''",
                [code],
                |r| r.get(0),
            )
            .unwrap();
        assert!(n > 0, "{label}行须带辅助维度，测试才有意义");
    }
    drop(c);
    let mut s = Session {
        path: path.clone(),
        db: Some(db::open(&path).unwrap()),
        ..Default::default()
    };
    let job = Desk::default();
    真实计算(&mut s, &job);
    let before = 账龄行数(s.db.as_ref().unwrap());
    assert!(before > 0);

    // 票据开关关闭（默认）：票据规则、范围外科目规则变化均不得清空有效结果。
    s.act("config", json!({"key":"1121","rule":"客户"}), &job).unwrap();
    assert_eq!(
        账龄行数(s.db.as_ref().unwrap()),
        before,
        "未参与计算的票据规则变化不得清空结果"
    );
    s.act("config", json!({"key":"9999","rule":"客户"}), &job).unwrap();
    assert_eq!(
        账龄行数(s.db.as_ref().unwrap()),
        before,
        "范围外科目规则变化不得清空结果"
    );
    // 仅存于票据/范围外行的客商归并：不涉及实际参与计算的客商，不得清空。
    let p1 = s
        .act(
            "analysisPrefs",
            json!({"save":true,"baseRev":0,"aliases":[
                {"year":2026,"type":"客户","name":"票客","code":"","id":"U9","label":"票客合并","book":""}
            ]}),
            &job,
        )
        .unwrap();
    assert_eq!(p1["baseRev"], 1, "{p1}");
    assert_eq!(
        账龄行数(s.db.as_ref().unwrap()),
        before,
        "仅票据行客商的归并不得清空结果"
    );
    let p2 = s
        .act(
            "analysisPrefs",
            json!({"save":true,"baseRev":1,"aliases":[
                {"year":2026,"type":"客户","name":"外客","code":"","id":"U10","label":"外客合并","book":""}
            ]}),
            &job,
        )
        .unwrap();
    assert_eq!(p2["baseRev"], 2, "{p2}");
    assert_eq!(
        账龄行数(s.db.as_ref().unwrap()),
        before,
        "仅范围外科目行客商的归并不得清空结果"
    );

    // 打开票据开关计算后，票据规则属于实际依赖；变化须清空结果。
    s.act(
        "agingSettings",
        json!({"startDate":"2026-01-01","cutoffDate":"2026-12-31","limitsDays":[365,1095],"includeBills":true}),
        &job,
    )
    .unwrap();
    let calc = s.act("agingCalculate", json!({}), &job).unwrap();
    assert_eq!(calc["saved"], true, "{calc}");
    assert!(账龄行数(s.db.as_ref().unwrap()) > 0);
    s.act("config", json!({"key":"1121","rule":""}), &job).unwrap();
    assert_eq!(
        账龄行数(s.db.as_ref().unwrap()),
        0,
        "票据纳入计算后票据规则变化须清空结果"
    );

    // 明确声明纳入范围后，范围外科目成为实际依赖；其规则变化须清空结果。
    s.act(
        "agingSettings",
        json!({"startDate":"2026-01-01","cutoffDate":"2026-12-31","limitsDays":[365,1095],
            "includeBills":false,"subjectScope":[{"level":"9999","category":"应收账款"}]}),
        &job,
    )
    .unwrap();
    let calc = s.act("agingCalculate", json!({}), &job).unwrap();
    assert_eq!(calc["saved"], true, "{calc}");
    assert!(账龄行数(s.db.as_ref().unwrap()) > 0);
    s.act("config", json!({"key":"9999","rule":""}), &job).unwrap();
    assert_eq!(
        账龄行数(s.db.as_ref().unwrap()),
        0,
        "声明纳入范围后该科目规则变化须清空结果"
    );
}

// 清理失败残留：旧计算余额仍拒读，但人工核实历史记录必须仍可查看。
#[test]
fn 清理残留时核实历史记录仍可查看() {
    let path = 建账含待核实("残留历史");
    let mut s = Session {
        path: path.clone(),
        db: Some(db::open(&path).unwrap()),
        ..Default::default()
    };
    let job = Desk::default();
    s.act(
        "agingSettings",
        json!({"startDate":"2026-01-01","cutoffDate":"2026-12-31","limitsDays":[365,1095],"includeBills":false}),
        &job,
    )
    .unwrap();
    s.act("agingCalculate", json!({}), &job).unwrap();
    let rv = s.act("aging", json!({"view":"reviews"}), &job).unwrap();
    let pid = rv["pending"][0]["id"].as_str().unwrap().to_owned();
    s.act(
        "agingReview",
        json!({"id":pid,"decision":"退回待核实","basis":"清理残留前的人工判断","cutoffDate":"2026-12-31"}),
        &job,
    )
    .unwrap();
    s.act("agingCalculate", json!({}), &job).unwrap();
    s.db
        .as_ref()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail_aging_delete2 BEFORE DELETE ON analysis_results
             WHEN old.kind='账龄' BEGIN SELECT RAISE(ABORT,'模拟清理失败'); END;",
        )
        .unwrap();
    let summary = s
        .act("config", json!({"key":"1122","rule":"客户"}), &job)
        .unwrap();
    assert!(summary["agingWarning"].as_str().is_some(), "{summary}");
    assert!(
        s.act("aging", json!({"view":"status"}), &job).is_err(),
        "清理残留的旧计算余额必须拒读"
    );
    let history = s
        .act("aging", json!({"view":"reviews"}), &job)
        .expect("清理残留时核实历史记录仍须可查看");
    let rows = history["records"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{history}");
    assert_eq!(rows[0]["decision"], "退回待核实");
    assert!(history["pending"].as_array().is_none_or(|p| p.is_empty()), "{history}");
}

// 取消检查点接入真实耗时主体：取数、转户识别与逐户回放均可在中途取消并及时停止。
#[test]
fn 取数与逐户回放中途可取消() {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    let path = 临时账套("取消检查点");
    let mut c = db::open(&path).unwrap();
    let mut body = String::from(
        "公司,账簿,期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户\n",
    );
    for i in 1..=120 {
        let day = (i % 28) + 1;
        body.push_str(&format!(
            "甲,主,202606,2026-06-{day:02},记,{i},1122,应收账款,销售{i},10,,甲\n"
        ));
        body.push_str(&format!(
            "甲,主,202606,2026-06-{day:02},记,{i},6001,主营业务收入,销售{i},,10,\n"
        ));
    }
    let mut b = Batch::new(
        &c,
        vec![
            账表(
                "余额.csv",
                "科目编码,期初余额,累计借方,累计贷方,期末余额\n1122,0,1200,0,1200\n6001,0,0,1200,-1200",
            ),
            账表("序时账.csv", &body),
        ],
    )
    .unwrap();
    b.cards[0].year = "2026".into();
    b.preview(&mut c).unwrap();
    b.commit(&mut c, "更新").unwrap();
    drop(c);
    let c = db::open(&path).unwrap();

    // 取数：逐行读取中途取消。
    let calls = AtomicUsize::new(0);
    let cancelled = || calls.fetch_add(1, SeqCst) >= 25;
    let err = match crate::aging::data::build_cancellable(
        &c,
        "2026-01-01",
        "2026-12-31",
        &[365, 1095],
        false,
        &[],
        &[],
        &cancelled,
    ) {
        Ok(_) => panic!("取消标记已置位，取数不得成功返回"),
        Err(e) => e,
    };
    assert!(format!("{err:#}").contains("取消"), "{err:#}");
    assert!(
        calls.load(SeqCst) <= 30,
        "取数须在中途及时停止，实际检查 {} 次",
        calls.load(SeqCst)
    );

    let input = crate::aging::data::build(
        &c,
        "2026-01-01",
        "2026-12-31",
        &[365, 1095],
        false,
        &[],
        &[],
    )
    .unwrap();
    let rows = crate::aging::flow::postings(&input.journal);
    assert!(rows.len() >= 120, "真实合成账应有多笔回放分录，实际 {}", rows.len());
    let empty: std::collections::BTreeMap<(String, String), i64> =
        std::collections::BTreeMap::new();
    let none: std::collections::BTreeMap<(i64, i64), i64> = std::collections::BTreeMap::new();

    // 转户识别：扫描分录中途取消。
    let calls2 = AtomicUsize::new(0);
    let cancelled2 = || calls2.fetch_add(1, SeqCst) >= 10;
    let err = crate::aging::flow::review_transfers_cancellable(
        &rows,
        &empty,
        "2026-12-31",
        &[],
        &none,
        &cancelled2,
    )
    .unwrap_err();
    assert!(format!("{err:#}").contains("取消"), "{err:#}");
    assert!(
        calls2.load(SeqCst) <= 15,
        "自动识别须在中途及时停止，实际检查 {} 次",
        calls2.load(SeqCst)
    );

    // 逐户回放主体：处理分录中途取消。
    let buckets = crate::aging::buckets::Buckets::from_limits(&[365, 1095]).unwrap();
    let calls3 = AtomicUsize::new(0);
    let cancelled3 = || calls3.fetch_add(1, SeqCst) >= 40;
    let mut ledger = crate::aging::flow::Ledger::new("2026-12-31", buckets, Some("2026-01-01"));
    let err = ledger
        .run_cancellable(&input.opening, &rows, Vec::new(), &cancelled3)
        .unwrap_err();
    assert!(format!("{err:#}").contains("取消"), "{err:#}");
    assert!(
        calls3.load(SeqCst) <= 45,
        "逐户回放须在中途及时停止，实际检查 {} 次",
        calls3.load(SeqCst)
    );
}

// 原任务键语义（数字 1 与字符串 "1" 不混同）与新账龄命名空间互不干扰。
#[test]
fn 原任务键不混同且与账龄编号隔离() {
    use std::sync::atomic::Ordering::SeqCst;
    let desk = Desk::default();
    let (num, _) = desk.export_job(&json!(1)).unwrap();
    let (text, _) = desk.export_job(&json!("1")).unwrap();
    assert!(!Arc::ptr_eq(&num, &text), "数字 1 与字符串 \"1\" 不得混用同一任务");
    desk.cancel(Some(json!(1)));
    assert_eq!(num.load(SeqCst), 2);
    assert_eq!(text.load(SeqCst), 1, "取消数字 1 不得误停字符串 \"1\" 任务");
    desk.cancel(Some(json!("1")));
    assert_eq!(text.load(SeqCst), 2);
    assert_eq!(num.load(SeqCst), 2);
    // 原任务若恰好使用 aging: 开头的字符串编号，只要没有同名账龄任务，
    // 取消仍应作用在原任务上；账龄任务登记后按账龄命名空间隔离处理。
    let (orig, _) = desk.export_job(&json!("aging:原任务")).unwrap();
    desk.cancel(Some(json!("aging:原任务")));
    assert_eq!(orig.load(SeqCst), 2, "无同名账龄任务时不得吞掉原任务取消");
    let key = aging_job_key(&json!({"jobId":"aging:原任务"}));
    assert_eq!(key, "aging:原任务");
    let aging = desk.aging_register(&key).unwrap();
    desk.cancel(Some(json!("aging:原任务")));
    assert_eq!(aging.load(SeqCst), 1, "账龄任务登记后取消应命中账龄命名空间");
    assert_eq!(orig.load(SeqCst), 2, "不连带重复递增原任务");
}

// 四阶复核补正3-4：桌面查询只读已保存结果，拒绝内联试算或试算来源；
// 桌面不允许 agingTrial 持锁执行私带试算，但保留正常已保存计算与查询。
#[test]
fn 补正_桌面拒绝内联试算与持锁试算() {
    let path = 建账导入应收("桌面拒绝试算");
    let mut s = Session {
        path: path.clone(),
        db: Some(db::open(&path).unwrap()),
        ..Default::default()
    };
    let job = Desk::default();
    let rid = 真实计算(&mut s, &job);
    let trial = crate::aging::calculate(
        s.db.as_ref().unwrap(),
        &json!({"startDate": "2026-01-01", "cutoffDate": "2026-12-31"}),
    )
    .unwrap();
    // 内联 trial 对象（source=saved 默认）不得被桌面查询接收。
    let err = s
        .act("aging", json!({"view": "status", "trial": trial.clone()}), &job)
        .unwrap_err()
        .to_string();
    assert!(err.contains("不接受内联试算") || err.contains("临时试算"), "{err}");
    // source=trial 同样拒绝，不能借查询通道跨账注入。
    let err = s
        .act("aging", json!({"view": "parties", "source": "trial", "trial": trial.clone()}), &job)
        .unwrap_err()
        .to_string();
    assert!(err.contains("不接受内联试算") || err.contains("试算来源"), "{err}");
    // 桌面 agingTrial 明确拒绝，不在会话锁内运行私带试算。
    let err = s
        .act("agingTrial", json!({"startDate": "2026-01-01", "cutoffDate": "2026-12-31"}), &job)
        .unwrap_err()
        .to_string();
    assert!(err.contains("桌面端不支持 agingTrial") || err.contains("agingTrial"), "{err}");
    // 拒绝后会话可用、已保存结果未受影响，真实保存查询仍正常。
    let st = s.act("aging", json!({"view": "status"}), &job).unwrap();
    assert_eq!(st["state"], "ready");
    assert_eq!(st["resultId"], rid.as_str());
    let p = s.act("aging", json!({"view": "parties", "resultId": rid, "cutoffDate": "2026-12-31"}), &job).unwrap();
    assert_eq!(p["total"], 2, "{p}");
    assert_eq!(p["trial"], json!(false));
    assert_eq!(p["startDate"], "2026-01-01");
    // 保存查询传错起算日仍拒绝，不改标签。
    let err = s.act("aging", json!({"view": "parties", "resultId": rid, "cutoffDate": "2026-12-31", "startDate": "2099-01-01"}), &job).unwrap_err().to_string();
    assert!(err.contains("起算日") && err.contains("不符"), "{err}");
}

// 四阶复核补正5-7：CLI 试算单日/列表二选一与重复、顺序、范围校验；多日试算状态逐段、
// 各日明细/核对/来源查询与同请求类型化导出；临时标识与预览独立。
#[test]
fn 补正_CLI试算多日状态各日查询与导出() {
    let path = 建账导入应收("CLI多日");
    let before = std::fs::read(&path).unwrap();
    let mut session = cli::open_session(&path).unwrap();
    let desk = Desk::default();
    let mut state = cli::StepState::default();
    let step = |s: &mut Session, st: &mut cli::StepState, v: Value| {
        cli::run_one_step(s, st, &desk, &v)
    };
    // 单日与列表二选一，列表重复、起算晚于截止、超可用范围均拒绝。
    let both = step(&mut session, &mut state, json!({"op": "agingTrial", "a": {
        "startDate": "2026-01-01", "cutoffDate": "2026-06-30",
        "cutoffDates": ["2026-06-30"]
    }}));
    assert_eq!(both["ok"], false, "{both}");
    assert!(both["error"].as_str().unwrap_or("").contains("二选一"), "{both}");
    let neither = step(&mut session, &mut state, json!({"op": "agingTrial", "a": {"startDate": "2026-01-01"}}));
    assert_eq!(neither["ok"], false, "{neither}");
    assert!(neither["error"].as_str().unwrap_or("").contains("二选一"), "{neither}");
    let dup = step(&mut session, &mut state, json!({"op": "agingTrial", "a": {
        "startDate": "2026-01-01", "cutoffDates": ["2026-06-30", "2026-06-30"]
    }}));
    assert_eq!(dup["ok"], false, "{dup}");
    assert!(dup["error"].as_str().unwrap_or("").contains("不得重复"), "{dup}");
    let ord = step(&mut session, &mut state, json!({"op": "agingTrial", "a": {
        "startDate": "2026-12-31", "cutoffDate": "2026-06-30"
    }}));
    assert_eq!(ord["ok"], false, "{ord}");
    assert!(ord["error"].as_str().unwrap_or("").contains("晚于截止日"), "{ord}");
    let future = step(&mut session, &mut state, json!({"op": "agingTrial", "a": {
        "startDate": "2026-01-01", "cutoffDate": "2099-12-31"
    }}));
    assert_eq!(future["ok"], false, "{future}");
    {
        let e = future["error"].as_str().unwrap_or("");
        assert!(e.contains("超出可用范围") && e.contains("最晚可用日 2026-12-31"), "{future}");
    }
    let past = step(&mut session, &mut state, json!({"op": "agingTrial", "a": {
        "startDate": "2025-12-31", "cutoffDate": "2026-12-31"
    }}));
    assert_eq!(past["ok"], false, "{past}");
    {
        let e = past["error"].as_str().unwrap_or("");
        assert!(e.contains("超出可用范围") && e.contains("最早可用日 2026-01-01"), "{past}");
    }
    assert!(state.aging_trial.is_none(), "被拒绝的试算不得留在步骤状态");
    // 合法多日试算：一次试算两个截止日，返回摘要与逐段状态。
    let tr = step(&mut session, &mut state, json!({"op": "agingTrial", "a": {
        "startDate": "2026-01-01",
        "cutoffDates": ["2026-06-30", "2026-12-31"],
        "limitsDays": [365, 1095],
        "includeBills": false
    }}));
    assert_eq!(tr["ok"], true, "{tr}");
    let d = &tr["data"];
    assert_eq!(d["trial"], json!(true));
    assert_eq!(d["preview"], json!(false));
    assert_eq!(d["exportable"], json!(true));
    assert_eq!(d["cutoffDates"], json!(["2026-06-30", "2026-12-31"]));
    assert_eq!(d["sections"].as_array().unwrap().len(), 2);
    assert_eq!(d["sections"][0]["cutoffDate"], "2026-06-30");
    assert_eq!(d["sections"][0]["preview"], json!(false));
    assert_eq!(d["sections"][0]["exportable"], json!(true));
    assert_eq!(d["sections"][1]["cutoffDate"], "2026-12-31");
    let rid = d["resultId"].as_str().unwrap().to_owned();
    assert!(!rid.is_empty());
    // 整体状态：trial 为真，分段与顶部预览/可导出一致。
    let st = step(&mut session, &mut state, json!({"op": "aging", "a": {
        "source": "trial", "view": "status"
    }}));
    assert_eq!(st["ok"], true, "{st}");
    assert_eq!(st["data"]["trial"], json!(true));
    assert_eq!(st["data"]["preview"], json!(false));
    assert_eq!(st["data"]["exportable"], json!(true));
    assert_eq!(st["data"]["sections"].as_array().unwrap().len(), 2);
    // 各日状态、明细、来源与核对均可按截止日查询。
    for day in ["2026-06-30", "2026-12-31"] {
        let ds = step(&mut session, &mut state, json!({"op": "aging", "a": {
            "source": "trial", "view": "status", "cutoffDate": day
        }}));
        assert_eq!(ds["ok"], true, "{day} {ds}");
        assert_eq!(ds["data"]["trial"], json!(true));
        assert_eq!(ds["data"]["cutoffDate"], day);
        assert_eq!(ds["data"]["preview"], json!(false));
        assert_eq!(ds["data"]["exportable"], json!(true));
        let q = step(&mut session, &mut state, json!({"op": "aging", "a": {
            "source": "trial", "view": "parties", "cutoffDate": day
        }}));
        assert_eq!(q["ok"], true, "{day} {q}");
        assert_eq!(q["data"]["trial"], json!(true));
        assert_eq!(q["data"]["cutoffDate"], day);
        assert_eq!(q["data"]["total"], 2, "{day} {q}");
        let closings: Vec<&str> = q["data"]["rows"].as_array().unwrap().iter()
            .map(|r| r["closing"].as_str().unwrap()).collect();
        assert_eq!(closings.iter().filter(|c| **c == "60.0000").count(), 1, "{day} {closings:?}");
        assert_eq!(closings.iter().filter(|c| **c == "40.0000").count(), 1, "{day} {closings:?}");
        let rc = step(&mut session, &mut state, json!({"op": "aging", "a": {
            "source": "trial", "view": "reconcile", "cutoffDate": day
        }}));
        assert_eq!(rc["ok"], true, "{day} {rc}");
        assert!(rc["data"]["rows"].as_array().unwrap().iter().any(|r| r["code"] == "1122"), "{day} {rc}");
        let src = step(&mut session, &mut state, json!({"op": "aging", "a": {
            "source": "trial", "view": "sources", "cutoffDate": day,
            "code": "1122", "party": "甲"
        }}));
        assert_eq!(src["ok"], true, "{day} {src}");
        assert!(src["data"]["rows"].as_array().is_some_and(|l| !l.is_empty()), "{day} {src}");
    }
    let miss = step(&mut session, &mut state, json!({"op": "aging", "a": {
        "source": "trial", "view": "status", "cutoffDate": "2027-01-01"
    }}));
    assert_eq!(miss["ok"], false, "{miss}");
    assert!(miss["error"].as_str().unwrap_or("").contains("未包含截止日"), "{miss}");
    let wrong_start = step(&mut session, &mut state, json!({"op": "aging", "a": {
        "source": "trial", "view": "status", "startDate": "2099-01-01"
    }}));
    assert_eq!(wrong_start["ok"], false, "{wrong_start}");
    {
        let e = wrong_start["error"].as_str().unwrap_or("");
        assert!(e.contains("起算日") && e.contains("不符"), "{wrong_start}");
    }
    let list_on_query = step(&mut session, &mut state, json!({"op": "aging", "a": {
        "source": "trial", "view": "status", "cutoffDates": ["2026-06-30"]
    }}));
    assert_eq!(list_on_query["ok"], false, "{list_on_query}");
    assert!(list_on_query["error"].as_str().unwrap_or("").contains("cutoffDates"), "{list_on_query}");
    // 同请求类型化试算导出：直接使用步骤状态中的真实结构，文件生成且仍标临时试算。
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let out_path = std::env::temp_dir().join(format!("补正-多日试算导出-{}-{stamp}.xlsx", std::process::id()));
    let ex = step(&mut session, &mut state, json!({"op": "export", "a": {
        "path": out_path.to_string_lossy(),
        "aging": {"resultId": rid, "trial": true}
    }}));
    assert_eq!(ex["ok"], true, "{ex}");
    assert_eq!(ex["data"]["trial"], json!(true));
    assert!(out_path.is_file(), "导出文件应生成");
    let bytes = std::fs::read(&out_path).unwrap();
    assert!(bytes.len() > 1000 && bytes.starts_with(b"PK"), "应为 xlsx 工作簿");
    // 导出编号不符拒绝，且不生成文件。
    let wrong_path = std::env::temp_dir().join(format!("补正-多日试算导出-错-{}-{stamp}.xlsx", std::process::id()));
    let bad = step(&mut session, &mut state, json!({"op": "export", "a": {
        "path": wrong_path.to_string_lossy(),
        "aging": {"resultId": "错编号", "trial": true}
    }}));
    assert_eq!(bad["ok"], false, "{bad}");
    assert!(!wrong_path.exists(), "拒绝时不得生成文件");
    drop(session);
    // 全程只读：账套文件字节不变且未为试算建表或写回结果。
    let after = std::fs::read(&path).unwrap();
    assert_eq!(before, after, "试算、查询与试算导出不得改变账套文件");
    let c = db::open(&path).unwrap();
    assert!(crate::aging::store::read_header(&c).unwrap().is_none(), "试算不得写回保存结果");
    let n: i64 = c.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='analysis_results'",
        [], |r| r.get(0),
    ).unwrap();
    assert_eq!(n, 0, "未使用账龄的账套不得因试算建表");
}

// 四阶复核补正6-7：CLI 试算期初按步骤内试算快照列示分档标签，与已保存设置不同不混用；
// all/full 取全与分页参数真实生效。
#[test]
fn 补正_CLI试算opening标签一致与full生效() {
    let path = 临时账套("CLI期初标签");
    let mut c = db::open(&path).unwrap();
    let sh = |name: &str, body: &str| read::Sheet {
        file: name.into(),
        sheet: "表一".into(),
        format: "CSV".into(),
        rows: body.lines().map(|l| l.split(',').map(String::from).collect()).collect(),
        ..Default::default()
    };
    let mut b = Batch::new(
        &c,
        vec![
            sh("辅助余额", "期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额\n202601,1122,应收账款,甲,100,,,100"),
            sh("序时账", "期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户\n202601,2026-01-10,记,1,1122,应收账款,赊销,20,,甲\n202601,2026-01-10,记,1,6001,主营业务收入,销售,,20,"),
        ],
    )
    .unwrap();
    b.preview(&mut c).unwrap();
    b.commit(&mut c, "更新").unwrap();
    crate::aging::save_settings(&c, &json!({
        "save": true, "startDate": "2026-01-01", "cutoffDate": "2026-12-31",
        "limitsDays": [365, 1095], "includeBills": false
    })).unwrap();
    drop(c);
    let mut session = cli::open_session(&path).unwrap();
    let desk = Desk::default();
    let mut state = cli::StepState::default();
    let step = |s: &mut Session, st: &mut cli::StepState, v: Value| {
        cli::run_one_step(s, st, &desk, &v)
    };
    // 已保存视图按已保存 [365,1095] 标签三档。
    let saved = step(&mut session, &mut state, json!({"op": "aging", "a": {"view": "opening"}}));
    assert_eq!(saved["ok"], true, "{saved}");
    assert_eq!(saved["data"]["limitsDays"], json!([365, 1095]));
    let saved_band_labels: Vec<String> = crate::aging::buckets::Buckets::from_limits(&[365, 1095]).unwrap().labels();
    for label in &saved_band_labels {
        assert!(saved["data"]["cols"].as_array().unwrap().iter().any(|v| v == label), "已保存标签缺少 {label}：{}", saved["data"]["cols"]);
    }
    // 试算 [30,60]：摘要与 opening 行、列标签均取试算快照，不混用已保存六列/三档标签。
    let tr = step(&mut session, &mut state, json!({"op": "agingTrial", "a": {
        "startDate": "2026-01-01", "cutoffDate": "2026-12-31",
        "limitsDays": [30, 60], "includeBills": false
    }}));
    assert_eq!(tr["ok"], true, "{tr}");
    let op = step(&mut session, &mut state, json!({"op": "aging", "a": {
        "source": "trial", "view": "opening"
    }}));
    assert_eq!(op["ok"], true, "{op}");
    assert_eq!(op["data"]["trial"], json!(true));
    assert_eq!(op["data"]["limitsDays"], json!([30, 60]));
    assert_eq!(op["data"]["bandCount"], 3);
    let trial_labels: Vec<String> = crate::aging::buckets::Buckets::from_limits(&[30, 60]).unwrap().labels();
    let mut expected_cols = vec![
        "科目编码".to_string(), "科目名称".to_string(), "往来单位".to_string(),
        "方向".to_string(), "日初余额".to_string(),
    ];
    expected_cols.extend(trial_labels.iter().cloned());
    expected_cols.push("期初依据".to_string());
    let cols: Vec<String> = op["data"]["cols"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
    assert_eq!(cols, expected_cols, "试算期初列标签须与试算分档一致，不得补第4档");
    assert!(cols.iter().all(|c| !c.contains("第4档")), "{cols:?}");
    let rows = op["data"]["rows"].as_array().unwrap();
    assert!(!rows.is_empty(), "{op}");
    let jia = rows.iter().find(|r| r["cells"][0] == "1122").expect("应有应收账款行");
    assert_eq!(jia["cells"].as_array().unwrap().len(), cols.len(), "每行单元格数须与列数一致");
    assert_eq!(jia["cells"][4], "100.0000");
    assert_eq!(jia["cells"][5], "100.0000", "首档 100");
    assert_eq!(jia["cells"][6], "0.0000");
    assert_eq!(jia["cells"][7], "0.0000");
    // opening 走全量取全分支：all=true 与 full=true 均返回全部行并给出分组。
    let all_op = step(&mut session, &mut state, json!({"op": "aging", "a": {
        "source": "trial", "view": "opening", "all": true
    }}));
    assert_eq!(all_op["ok"], true, "{all_op}");
    assert_eq!(all_op["data"]["rows"].as_array().unwrap().len(), rows.len());
    assert_eq!(all_op["data"]["hasMore"], json!(false));
    assert_eq!(all_op["data"]["pages"], json!([{"index": 0, "returned": rows.len()}]));
    let full_op = step(&mut session, &mut state, json!({"op": "aging", "a": {
        "source": "trial", "view": "opening", "full": true
    }}));
    assert_eq!(full_op["ok"], true, "{full_op}");
    assert_eq!(full_op["data"]["rows"].as_array().unwrap().len(), rows.len());
    assert_eq!(full_op["data"]["pages"], all_op["data"]["pages"]);
}

// 四阶复核补正7：CLI 账龄查询 full:true 与 all:true 均返回全部行与分组，
// full:false 仍按页返回，不再出现接收字段却静默只回首页。
#[test]
fn 补正_CLI_full与all均取全() {
    let path = 临时账套("CLI取全");
    let mut c = db::open(&path).unwrap();
    let mut body = String::from("期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户\n");
    for i in 0..520 {
        body.push_str(&format!("202601,2026-01-10,记,1,1122,应收账款,赊销,10,,客户{i:03}\n"));
    }
    body.push_str("202601,2026-01-10,记,1,6001,主营业务收入,销售,,5200,\n");
    let mut sheet = 账表("序时账", &body);
    sheet.format = "CSV".into();
    let mut b = Batch::new(&c, vec![sheet]).unwrap();
    b.preview(&mut c).unwrap();
    b.commit(&mut c, "更新").unwrap();
    drop(c);
    let mut session = cli::open_session(&path).unwrap();
    let desk = Desk::default();
    let mut state = cli::StepState::default();
    let step = |s: &mut Session, st: &mut cli::StepState, v: Value| {
        cli::run_one_step(s, st, &desk, &v)
    };
    let tr = step(&mut session, &mut state, json!({"op": "agingTrial", "a": {
        "startDate": "2026-01-01", "cutoffDate": "2026-01-31",
        "limitsDays": [365]
    }}));
    assert_eq!(tr["ok"], true, "{tr}");
    let full_true = step(&mut session, &mut state, json!({"op": "aging", "a": {
        "source": "trial", "view": "parties", "full": true
    }}));
    assert_eq!(full_true["ok"], true, "{full_true}");
    assert_eq!(full_true["data"]["total"], 520, "{full_true}");
    assert_eq!(full_true["data"]["count"], 520);
    assert_eq!(full_true["data"]["rows"].as_array().unwrap().len(), 520);
    assert_eq!(full_true["data"]["hasMore"], json!(false));
    assert_eq!(
        full_true["data"]["pages"],
        json!([{"index": 0, "returned": 512}, {"index": 512, "returned": 8}])
    );
    let all_true = step(&mut session, &mut state, json!({"op": "aging", "a": {
        "source": "trial", "view": "parties", "all": true
    }}));
    assert_eq!(all_true["ok"], true, "{all_true}");
    assert_eq!(all_true["data"]["rows"].as_array().unwrap().len(), 520);
    assert_eq!(all_true["data"]["pages"], full_true["data"]["pages"]);
    assert_eq!(all_true["data"]["totals"], full_true["data"]["totals"]);
    let full_false = step(&mut session, &mut state, json!({"op": "aging", "a": {
        "source": "trial", "view": "parties", "full": false
    }}));
    assert_eq!(full_false["ok"], true, "{full_false}");
    assert_eq!(full_false["data"]["rows"].as_array().unwrap().len(), 512);
    assert_eq!(full_false["data"]["hasMore"], json!(true));
    assert!(full_false["data"].get("pages").is_none());
    // 显式 index=512 仍能翻到第二页全部剩余行。
    let second = step(&mut session, &mut state, json!({"op": "aging", "a": {
        "source": "trial", "view": "parties", "full": false, "index": 512
    }}));
    assert_eq!(second["ok"], true, "{second}");
    assert_eq!(second["data"]["rows"].as_array().unwrap().len(), 8);
    assert_eq!(second["data"]["hasMore"], json!(false));
}

// ── 第五阶段：真实导出落盘核验、取消、拒覆盖与合成账套夹具 ──

use std::path::Path;

fn 五阶时间戳() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}

fn 五阶唯一目录(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "账龄五阶-{tag}-{}-{}",
        std::process::id(),
        五阶时间戳()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn 五阶导入(path: &PathBuf, balance: &str, journal: &str) {
    let mut c = db::open(path).unwrap();
    let mut b = Batch::new(
        &c,
        vec![账表("余额.csv", balance), 账表("序时账.csv", journal)],
    )
    .unwrap();
    b.cards[0].year = "2026".into();
    b.preview(&mut c).unwrap();
    b.commit(&mut c, "更新").unwrap();
}

fn 五阶分户账(path: &PathBuf, n: usize) {
    let total = n as i64 * 10;
    let balance = format!(
        "科目编码,期初余额,累计借方,累计贷方,期末余额\n1122,0,{total},0,{total}\n6001,0,0,{total},-{total}"
    );
    let mut journal = String::from(
        "公司,账簿,期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户\n",
    );
    for i in 1..=n {
        journal.push_str(&format!(
            "甲,主,202606,2026-06-15,记,{i},1122,应收账款,销售货款,10,,客户{i:04}\n"
        ));
        journal.push_str(&format!(
            "甲,主,202606,2026-06-15,记,{i},6001,主营业务收入,销售收入,,10,\n"
        ));
    }
    五阶导入(path, &balance, &journal);
}

const 五阶真实余额: &str =
    "科目编码,期初余额,累计借方,累计贷方,期末余额\n1122,0,2500,300,2200\n1001,0,300,0,300\n6001,0,0,2500,-2500";

const 五阶真实序时: &str = "公司,账簿,期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户\n\
甲,主,202603,2026-03-10,记,1,1122,应收账款,赊销货款,1200,,客户甲\n\
甲,主,202603,2026-03-10,记,1,6001,主营业务收入,销售收入,,1200,\n\
甲,主,202609,2026-09-10,记,2,1122,应收账款,赊销货款,800,,客户乙\n\
甲,主,202609,2026-09-10,记,2,6001,主营业务收入,销售收入,,800,\n\
甲,主,202612,2026-12-20,记,3,1122,应收账款,赊销货款,500,,客户甲\n\
甲,主,202612,2026-12-20,记,3,6001,主营业务收入,销售收入,,500,\n\
甲,主,202612,2026-12-25,记,4,1001,银行存款,收回货款,300,,\n\
甲,主,202612,2026-12-25,记,4,1122,应收账款,收回货款,,300,客户甲";

const 五阶待核实余额: &str =
    "科目编码,期初余额,累计借方,累计贷方,期末余额\n1122,0,160,60,100\n6001,0,0,100,-100";

const 五阶待核实序时: &str = "公司,账簿,期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户\n\
甲,主,202606,2026-06-01,记,1,1122,应收账款,销售甲,100,,甲\n\
甲,主,202606,2026-06-01,记,1,6001,主营业务收入,销售,,100,\n\
甲,主,202606,2026-06-15,记,2,1122,应收账款,往来调户 代收,,60,甲\n\
甲,主,202606,2026-06-15,记,2,1122,应收账款,往来调户 代收,60,,乙";

fn 五阶移入桌面(session: Session) -> Desk {
    let desk = Desk::default();
    *desk.inner.lock().unwrap() = session;
    desk
}

fn 五阶无临时残留(dir: &Path) -> bool {
    !五阶有临时文件(dir)
}

fn 五阶有临时文件(dir: &Path) -> bool {
    std::fs::read_dir(dir).unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".ledger-")
    })
}

fn 五阶无旁日志(path: &Path) {
    for ext in ["-wal", "-shm"] {
        let mut side = path.as_os_str().to_owned();
        side.push(ext);
        let side = PathBuf::from(side);
        assert!(
            !side.exists(),
            "关闭账套后不得留下旁日志：{}",
            side.display()
        );
    }
}

fn 五阶写样本(path: &PathBuf, value: &Value) {
    use std::io::Write;
    let text = serde_json::to_string_pretty(value).unwrap();
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

// 方案 5/6：桌面真实导出任务落盘前从磁盘回读并复用生成端工作簿校验；
// 同名拒绝覆盖，取消/核验失败不发布目标且不留临时文件，旧编号和未计算拒绝导出。
#[test]
fn 五阶_桌面导出落盘核验取消拒覆盖与旧号() {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    let path = 建账导入应收("五阶桌面导出");
    let desk = 桌面任务(&path, 1);
    let calc = aging_calculate_task(
        &desk,
        &json!({
            "jobId":"计算",
            "startDate":"2026-01-01",
            "cutoffDate":"2026-12-31",
            "limitsDays":[365,1095],
            "includeBills":false
        }),
    )
    .unwrap();
    assert_eq!(calc["saved"], true, "{calc}");
    let rid = calc["resultId"].as_str().unwrap().to_owned();
    let dir = 五阶唯一目录("桌面导出");

    // 真实桌面导出任务：写盘并落盘核验成功。
    let target = dir.join("桌面导出.xlsx");
    let out = aging_export_task(
        &desk,
        &json!({"jobId":"导出1","path":target,"resultId":rid,"cutoffDate":"2026-12-31"}),
    )
    .unwrap();
    assert_eq!(out["path"], json!(target));
    assert!(target.is_file(), "导出成功后目标文件应存在");
    let bytes = std::fs::read(&target).unwrap();
    assert!(bytes.starts_with(b"PK"), "应为 xlsx 工作簿");
    crate::aging::excel::verify_workbook_bytes(&bytes).unwrap();
    assert!(五阶无临时残留(&dir), "成功导出后不得残留临时文件");
    assert!(desk.aging_jobs.lock().unwrap().is_empty(), "任务结束须释放登记");

    // 同名目标已存在：拒绝覆盖，原文件字节不变。
    let err = aging_export_task(
        &desk,
        &json!({"jobId":"导出2","path":target,"resultId":rid,"cutoffDate":"2026-12-31"}),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("已存在") && err.contains("覆盖"), "{err}");
    assert_eq!(std::fs::read(&target).unwrap(), bytes, "拒绝覆盖不得改动原文件");
    assert!(五阶无临时残留(&dir));
    assert!(desk.aging_jobs.lock().unwrap().is_empty());

    // 同步入口同样落盘核验并拒绝覆盖。
    let sync_path = dir.join("同步导出.xlsx");
    let out = desk
        .inner
        .lock()
        .unwrap()
        .act(
            "agingExport",
            json!({"path":sync_path,"resultId":rid,"cutoffDate":"2026-12-31"}),
            &desk,
        )
        .unwrap();
    assert_eq!(out["path"], json!(sync_path));
    let sync_bytes = std::fs::read(&sync_path).unwrap();
    crate::aging::excel::verify_workbook_bytes(&sync_bytes).unwrap();
    let err = desk
        .inner
        .lock()
        .unwrap()
        .act("agingExport", json!({"path":sync_path,"resultId":rid}), &desk)
        .unwrap_err()
        .to_string();
    assert!(err.contains("已存在") || err.contains("覆盖"), "{err}");
    assert_eq!(std::fs::read(&sync_path).unwrap(), sync_bytes);
    assert!(五阶无临时残留(&dir));

    // 错编号、未知截止日、非法路径均拒绝且不产生文件。
    let cases = [
        (
            json!({"jobId":"错号","path":dir.join("错号.xlsx"),"resultId":"旧编号","cutoffDate":"2026-12-31"}),
            "不符或已失效",
            "错号.xlsx",
        ),
        (
            json!({"jobId":"错日","path":dir.join("错日.xlsx"),"resultId":rid,"cutoffDate":"2026-06-30"}),
            "未计算截止日",
            "错日.xlsx",
        ),
        (
            json!({"jobId":"相对","path":"相对路径.xlsx","resultId":rid,"cutoffDate":"2026-12-31"}),
            "绝对路径",
            "",
        ),
        (
            json!({"jobId":"后缀","path":dir.join("后缀.txt"),"resultId":rid,"cutoffDate":"2026-12-31"}),
            "xlsx",
            "后缀.txt",
        ),
        (
            json!({"jobId":"无目录","path":dir.join("不存在目录").join("目标.xlsx"),"resultId":rid,"cutoffDate":"2026-12-31"}),
            "目标目录不存在",
            "",
        ),
    ];
    for (args, needle, file) in cases {
        let err = aging_export_task(&desk, &args).unwrap_err().to_string();
        assert!(err.contains(needle), "{args} → {err}");
        if !file.is_empty() {
            assert!(!dir.join(file).exists(), "拒绝后不得生成 {file}");
        }
        assert!(五阶无临时残留(&dir));
    }
    // 同步入口错编号同样拒绝且不生成文件。
    let sync_bad = dir.join("同步错号.xlsx");
    let err = desk
        .inner
        .lock()
        .unwrap()
        .act(
            "agingExport",
            json!({"path":sync_bad,"resultId":"旧编号","cutoffDate":"2026-12-31"}),
            &desk,
        )
        .unwrap_err()
        .to_string();
    assert!(err.contains("不符或已失效"), "{err}");
    assert!(!sync_bad.exists());

    // 落盘核验本身：损坏字节不发布、取消在写盘/发布前生效、均无临时残留。
    let bad_target = dir.join("坏工作簿.xlsx");
    let err = Desk::default()
        .write_export_verified(&bad_target, b"not-a-workbook", || Ok(()))
        .unwrap_err()
        .to_string();
    assert!(err.contains("回读核验") || err.contains("工作簿"), "{err}");
    assert!(!bad_target.exists(), "核验失败不得发布目标文件");
    assert!(五阶无临时残留(&dir));

    let cancel_write = dir.join("取消写盘.xlsx");
    let writes = AtomicUsize::new(0);
    let err = Desk::default()
        .write_export_verified(&cancel_write, &bytes, || {
            if writes.fetch_add(1, SeqCst) >= 1 {
                anyhow::bail!("已取消导出");
            }
            Ok(())
        })
        .unwrap_err()
        .to_string();
    assert!(err.contains("已取消导出"), "{err}");
    assert!(!cancel_write.exists(), "取消不得发布目标文件");
    assert!(五阶无临时残留(&dir));

    let chunks = bytes.len().div_ceil(256 * 1024);
    let cancel_publish = dir.join("取消发布.xlsx");
    let checks = AtomicUsize::new(0);
    let threshold = 4 + chunks;
    let err = Desk::default()
        .write_export_verified(&cancel_publish, &bytes, || {
            if checks.fetch_add(1, SeqCst) + 1 >= threshold {
                anyhow::bail!("已取消导出");
            }
            Ok(())
        })
        .unwrap_err()
        .to_string();
    assert!(err.contains("已取消导出"), "{err}");
    assert!(!cancel_publish.exists(), "发布前取消不得发布目标文件");
    assert!(五阶无临时残留(&dir));

    // 模板导出真实命令：成功后文件存在，已存在同名时拒绝覆盖。
    let tpl = dir.join("期初模板.xlsx");
    let out = desk
        .inner
        .lock()
        .unwrap()
        .act(
            "agingTemplate",
            json!({"path":tpl,"startDate":"2026-01-01","limitsDays":[365,1095],"includeBills":false}),
            &desk,
        )
        .unwrap();
    assert_eq!(out["path"], json!(tpl));
    let tpl_bytes = std::fs::read(&tpl).unwrap();
    assert!(tpl_bytes.starts_with(b"PK") && tpl_bytes.len() > 1000);
    let err = desk
        .inner
        .lock()
        .unwrap()
        .act("agingTemplate", json!({"path":tpl}), &desk)
        .unwrap_err()
        .to_string();
    assert!(err.contains("已存在") || err.contains("覆盖"), "{err}");
    assert_eq!(std::fs::read(&tpl).unwrap(), tpl_bytes, "模板同名不得被覆盖");
    assert!(五阶无临时残留(&dir));
}

// 桌面导出任务真实取消：在任务登记后由取消入口置位，导出协作退出并返回空结果，
// 不发布目标文件，任务登记释放。
#[test]
fn 五阶_桌面导出任务真实取消() {
    use std::sync::atomic::AtomicUsize;
    let path = 五阶唯一目录("取消账").join("分户513.auditbook");
    五阶分户账(&path, 513);
    let desk = 桌面任务(&path, 0);
    let calc = aging_calculate_task(
        &desk,
        &json!({
            "jobId":"计算",
            "startDate":"2026-01-01",
            "cutoffDate":"2026-06-30",
            "limitsDays":[365],
            "includeBills":false
        }),
    )
    .unwrap();
    assert_eq!(calc["saved"], true, "{calc}");
    let rid = calc["resultId"].as_str().unwrap().to_owned();
    let dir = 五阶唯一目录("取消导出");
    let target = dir.join("取消目标.xlsx");
    let args = json!({
        "jobId":"取消任务",
        "path":target,
        "resultId":rid,
        "cutoffDate":"2026-06-30"
    });
    let key = "aging:取消任务";
    let observed = AtomicUsize::new(0);
    let result = std::thread::scope(|scope| {
        let handle = scope.spawn(|| aging_export_task(&desk, &args));
        loop {
            let present = desk.aging_jobs.lock().unwrap().contains_key(key);
            if present {
                observed.store(1, std::sync::atomic::Ordering::SeqCst);
                desk.cancel(Some(json!(key)));
                break;
            }
            if handle.is_finished() {
                break;
            }
            std::thread::yield_now();
        }
        handle.join().unwrap()
    });
    assert_eq!(observed.load(std::sync::atomic::Ordering::SeqCst), 1, "须在导出进行中登记任务");
    match result {
        Ok(v) => assert_eq!(v, Value::Null, "取消导出应返回空结果"),
        Err(e) => assert!(format!("{e:#}").contains("已取消导出"), "{e:#}"),
    }
    assert!(!target.exists(), "取消后不得发布目标文件");
    assert!(五阶无临时残留(&dir), "取消后不得残留临时文件");
    assert!(desk.aging_jobs.lock().unwrap().is_empty(), "取消结束须释放任务登记");
}

// 方案 3.3/5/6：导入后旧结果、旧编号查询与导出全部失效；非法写入拒绝且不清空有效结果；
// 重新计算得新编号后仅新编号可导出。
#[test]
fn 五阶_导入后旧结果旧号与导出全清() {
    let path = 建账导入应收("五阶导入清空");
    let desk = 桌面任务(&path, 0);
    let saved = aging_calculate_task(
        &desk,
        &json!({
            "jobId":"算1",
            "startDate":"2026-01-01",
            "cutoffDate":"2026-12-31",
            "limitsDays":[365,1095],
            "includeBills":false
        }),
    )
    .unwrap();
    assert_eq!(saved["saved"], true, "{saved}");
    let rid = saved["resultId"].as_str().unwrap().to_owned();
    let dir = 五阶唯一目录("导入清空导出");
    let ok_path = dir.join("清空前.xlsx");
    aging_export_task(
        &desk,
        &json!({"jobId":"导1","path":ok_path,"resultId":rid,"cutoffDate":"2026-12-31"}),
    )
    .unwrap();
    assert!(ok_path.is_file());

    // 非法设置与伪造核实编号写入被拒绝，原有效结果保留可读。
    assert!(desk
        .inner
        .lock()
        .unwrap()
        .act(
            "agingSettings",
            json!({"startDate":"2026-13-40","cutoffDate":"2026-12-31"}),
            &desk
        )
        .is_err());
    assert!(desk
        .inner
        .lock()
        .unwrap()
        .act(
            "agingReview",
            json!({"id":"不存在编号","decision":"退回待核实","cutoffDate":"2026-12-31"}),
            &desk
        )
        .is_err());
    let st = desk
        .inner
        .lock()
        .unwrap()
        .act("aging", json!({"view":"status"}), &desk)
        .unwrap();
    assert_eq!(st["state"], "ready", "{st}");
    assert_eq!(st["resultId"], rid.as_str());

    // 通过桌面导账提交入口导入新数据：同一事务清空旧账龄结果。
    {
        let mut s = desk.inner.lock().unwrap();
        let body = "公司,账簿,期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户\n\
            甲,主,202606,2026-06-01,记,1,1122,应收账款,销售,150,,甲\n\
            甲,主,202606,2026-06-01,记,1,6001,主营业务收入,销售,,150,";
        let cards = {
            let c = s.db.as_ref().unwrap();
            s.batch = Batch::new(c, vec![账表("序时账2.csv", body)]).unwrap();
            s.batch.cards.clone()
        };
        s.act("preview", json!({"cards":cards}), &desk).unwrap();
        let out = s.act("commit", json!({"key":"更新"}), &desk).unwrap();
        assert!(out.get("agingWarning").is_none(), "{out}");
    }
    let st = desk
        .inner
        .lock()
        .unwrap()
        .act("aging", json!({"view":"status"}), &desk)
        .unwrap();
    assert_eq!(st["state"], "not_calculated", "{st}");
    assert_eq!(st["resultId"], Value::Null, "{st}");
    // 旧编号查询与旧编号导出均被拒绝且不生成文件。
    let err = desk
        .inner
        .lock()
        .unwrap()
        .act(
            "aging",
            json!({"view":"parties","resultId":rid,"cutoffDate":"2026-12-31"}),
            &desk,
        )
        .unwrap_err()
        .to_string();
    assert!(err.contains("不符或已失效"), "{err}");
    let old_path = dir.join("旧号导出.xlsx");
    let err = aging_export_task(
        &desk,
        &json!({"jobId":"旧号","path":old_path,"resultId":rid,"cutoffDate":"2026-12-31"}),
    )
    .unwrap_err()
    .to_string();
    assert!(
        err.contains("尚未计算") || err.contains("不符或已失效"),
        "{err}"
    );
    assert!(!old_path.exists());

    // 重新计算得新编号；新编号可导出，旧编号仍被拒。
    let saved2 = aging_calculate_task(
        &desk,
        &json!({
            "jobId":"算2",
            "startDate":"2026-01-01",
            "cutoffDate":"2026-12-31",
            "limitsDays":[365,1095],
            "includeBills":false
        }),
    )
    .unwrap();
    assert_eq!(saved2["saved"], true, "{saved2}");
    let rid2 = saved2["resultId"].as_str().unwrap().to_owned();
    assert_ne!(rid2, rid, "重新计算应产生新结果编号");
    let new_path = dir.join("新号导出.xlsx");
    let out = aging_export_task(
        &desk,
        &json!({"jobId":"导2","path":new_path,"resultId":rid2,"cutoffDate":"2026-12-31"}),
    )
    .unwrap();
    assert_eq!(out["path"], json!(new_path));
    let new_bytes = std::fs::read(&new_path).unwrap();
    crate::aging::excel::verify_workbook_bytes(&new_bytes).unwrap();
    let old_path2 = dir.join("旧号新结果导出.xlsx");
    let err = aging_export_task(
        &desk,
        &json!({"jobId":"旧号2","path":old_path2,"resultId":rid,"cutoffDate":"2026-12-31"}),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("不符或已失效"), "{err}");
    assert!(!old_path2.exists());
}

// 后台 CLI 导出落盘核验与拒绝路径：成功落盘可回读、同名不覆盖、旧号/错日/非法名称均拒绝。
#[test]
fn 五阶_CLI导出落盘核验与拒绝路径() {
    let path = 建账导入应收("五阶CLI导出");
    let mut s = Session {
        path: path.clone(),
        db: Some(db::open(&path).unwrap()),
        ..Default::default()
    };
    let job = Desk::default();
    let rid = 真实计算(&mut s, &job);
    drop(s);
    let mut session = cli::open_session(&path).unwrap();
    let desk = Desk::default();
    let mut state = cli::StepState::default();
    let step = |s: &mut Session, st: &mut cli::StepState, v: Value| {
        cli::run_one_step(s, st, &desk, &v)
    };
    let dir = 五阶唯一目录("CLI导出");
    for invalid in [
        json!({"source":"未知"}), json!({"trial":"true"}), json!({"source":"trial","trial":false}),
        json!({"code":"1122"}), json!({"mode":"选区"}),
    ] {
        let path = dir.join("非法来源.xlsx");
        let bad = step(&mut session, &mut state, json!({"op":"export","a":{
            "path":path,"aging":invalid,"resultId":rid
        }}));
        assert_eq!(bad["ok"], false, "{bad}");
        assert!(!path.exists());
    }
    for view in ["reviews", "opening"] {
        let saved = step(&mut session, &mut state, json!({"op":"aging","a":{
            "view":view,"resultId":rid,"cutoffDate":"2026-12-31"
        }}));
        assert_eq!(saved["ok"], true, "{saved}");
        assert_eq!(saved["data"]["trial"],false);
        assert_eq!(saved["data"]["preview"],false);
    }
    let target = dir.join("CLI导出.xlsx");
    let ok = step(
        &mut session,
        &mut state,
        json!({"op":"export","a":{
            "path":target,
            "aging":{"resultId":rid,"cutoffDate":"2026-12-31"}
        }}),
    );
    assert_eq!(ok["ok"], true, "{ok}");
    assert_eq!(ok["data"]["trial"], json!(false));
    assert_eq!(ok["data"]["path"], json!(target.to_string_lossy()));
    let bytes = std::fs::read(&target).unwrap();
    crate::aging::excel::verify_workbook_bytes(&bytes).unwrap();
    assert!(五阶无临时残留(&dir));

    // 同名目标：拒绝覆盖且原文件不变。
    let over = step(
        &mut session,
        &mut state,
        json!({"op":"export","a":{
            "path":target,
            "aging":{"resultId":rid,"cutoffDate":"2026-12-31"}
        }}),
    );
    assert_eq!(over["ok"], false, "{over}");
    let e = over["error"].as_str().unwrap_or("");
    assert!(e.contains("已存在") && e.contains("覆盖"), "{over}");
    assert_eq!(std::fs::read(&target).unwrap(), bytes, "拒绝覆盖不得改动原文件");
    assert!(五阶无临时残留(&dir));

    // 旧编号、未计算截止日、非法路径名均拒绝且不生成文件。
    let cases: Vec<(Value, &str, Option<&str>)> = vec![
        (
            json!({"resultId":"旧编号","cutoffDate":"2026-12-31"}),
            "不符或已失效",
            Some("旧号.xlsx"),
        ),
        (
            json!({"resultId":rid,"cutoffDate":"2026-06-30"}),
            "未计算截止日",
            Some("错日.xlsx"),
        ),
        (json!({"resultId":rid,"cutoffDate":"2026-12-31"}), "", Some("相对.xlsx")),
    ];
    for (aging, needle, name) in cases {
        let p = if name == Some("相对.xlsx") {
            PathBuf::from("相对.xlsx")
        } else {
            dir.join(name.unwrap())
        };
        let r = step(
            &mut session,
            &mut state,
            json!({"op":"export","a":{"path":p,"aging":aging}}),
        );
        assert_eq!(r["ok"], false, "{p:?} {r}");
        let e = r["error"].as_str().unwrap_or("");
        if !needle.is_empty() {
            assert!(e.contains(needle), "{p:?} {r}");
        }
        if let Some(n) = name.filter(|n| *n != "相对.xlsx") {
            assert!(!dir.join(n).exists(), "拒绝后不得生成 {n}");
        }
        assert!(五阶无临时残留(&dir));
    }
    // Windows 非法导出名：保留设备名、数据流冒号、尾点、非 xlsx 扩展名、缺失目录。
    let bad_names = [
        (dir.join("CON.xlsx"), "保留设备名"),
        (dir.join("带流.xlsx:隐藏"), "冒号"),
        (dir.join("尾点.xlsx."), "句点"),
        (dir.join("错误扩展.xls"), "xlsx"),
        (dir.join("无此目录").join("目标.xlsx"), "导出目录不存在"),
    ];
    for (p, needle) in bad_names {
        let r = step(
            &mut session,
            &mut state,
            json!({"op":"export","a":{
                "path":p,
                "aging":{"resultId":rid,"cutoffDate":"2026-12-31"}
            }}),
        );
        assert_eq!(r["ok"], false, "{p:?} {r}");
        assert!(
            r["error"].as_str().unwrap_or("").contains(needle),
            "{p:?} {r}"
        );
        assert!(!p.exists(), "拒绝后不得生成 {}", p.display());
    }
    // 无同请求试算时的试算导出、内联试算对象均拒绝且不产生文件。
    let no_trial_path = dir.join("无试算.xlsx");
    let r = step(
        &mut session,
        &mut state,
        json!({"op":"export","a":{
            "path":no_trial_path,
            "aging":{"resultId":"任意","trial":true}
        }}),
    );
    assert_eq!(r["ok"], false, "{r}");
    assert!(!no_trial_path.exists());
    let inline_path = dir.join("内联试算.xlsx");
    let r = step(
        &mut session,
        &mut state,
        json!({"op":"export","a":{
            "path":inline_path,
            "aging":{"resultId":"任意","trial":{"resultId":"任意","trial":true}}
        }}),
    );
    assert_eq!(r["ok"], false, "{r}");
    assert!(r["error"].as_str().unwrap_or("").contains("内联"), "{r}");
    assert!(!inline_path.exists());
}

// 合成账套夹具：通过导账与桌面后台命令建立、计算、保存，生成可复用账套；
// 设置环境变量 WUJIE_FIXTURE_OUT 时同时保存桌面查询/导出响应样本，供真实 CLI 逐行比对。
#[test]
fn 五阶_合成账套生成与状态复核() {
    let out_root = std::env::var_os("WUJIE_FIXTURE_OUT").map(PathBuf::from);
    let root = match &out_root {
        Some(p) => p.clone(),
        None => 五阶唯一目录("合成账套"),
    };
    std::fs::create_dir_all(&root).unwrap();
    let check_dir = root.join("桌面核对");
    std::fs::create_dir_all(&check_dir).unwrap();
    let dump = |name: &str, v: &Value| {
        if out_root.is_some() {
            五阶写样本(&check_dir.join(name), v);
        }
    };
    let job = Desk::default();

    // 01 已保存：真实形态的序时账与余额表，跨月多档。
    let p01 = root.join("账套_01_已保存_真实序时余额.auditbook");
    assert!(!p01.exists(), "夹具目录应为新目录：{}", p01.display());
    五阶导入(&p01, 五阶真实余额, 五阶真实序时);
    let mut s01 = Session {
        path: p01.clone(),
        db: Some(db::open(&p01).unwrap()),
        ..Default::default()
    };
    s01.act(
        "agingSettings",
        json!({"startDate":"2026-01-01","cutoffDate":"2026-12-31",
            "limitsDays":[180,365,730],"includeBills":false}),
        &job,
    )
    .unwrap();
    let calc01 = s01.act("agingCalculate", json!({}), &job).unwrap();
    assert_eq!(calc01["saved"], true, "{calc01}");
    let rid01 = calc01["resultId"].as_str().unwrap().to_owned();
    let st01 = s01.act("aging", json!({"view":"status"}), &job).unwrap();
    assert_eq!(st01["state"], "ready", "{st01}");
    assert_eq!(st01["resultId"], rid01.as_str());
    assert_eq!(st01["preview"], json!(false), "{st01}");
    dump("01_status.json", &st01);
    let views = [
        ("01_subjects.json", json!({"view":"subjects","resultId":rid01,"cutoffDate":"2026-12-31"})),
        ("01_parties.json", json!({"view":"parties","resultId":rid01,"cutoffDate":"2026-12-31"})),
        ("01_sources.json", json!({"view":"sources","resultId":rid01,"cutoffDate":"2026-12-31","code":"1122","party":"客户甲"})),
        ("01_reconcile.json", json!({"view":"reconcile","resultId":rid01,"cutoffDate":"2026-12-31"})),
        ("01_reviews.json", json!({"view":"reviews","resultId":rid01,"cutoffDate":"2026-12-31"})),
        ("01_opening.json", json!({"view":"opening"})),
    ];
    let mut parties01 = Value::Null;
    for (name, args) in views {
        let v = s01
            .act("aging", args.clone(), &job)
            .unwrap_or_else(|e| panic!("{name} 查询失败：{e:#}"));
        assert!(v.is_object(), "{name}: {v}");
        if name == "01_parties.json" {
            assert_eq!(v["total"], 2, "{name}: {v}");
            parties01 = v.clone();
        }
        dump(name, &v);
    }
    assert_eq!(parties01["preview"], json!(false));
    // 真实桌面 all:true 响应（界面取全口径，含 pages 分页元数据），供界面真实响应回放。
    let all01 = s01
        .act(
            "aging",
            json!({"view":"parties","resultId":rid01,"cutoffDate":"2026-12-31","all":true}),
            &job,
        )
        .unwrap();
    assert_eq!(all01["rows"].as_array().unwrap().len(), 2, "{all01}");
    assert_eq!(all01["total"], json!(2), "{all01}");
    assert_eq!(all01["pages"], json!([{"index":0,"returned":2}]), "{all01}");
    dump("01_parties_all.json", &all01);
    let all_src01 = s01
        .act(
            "aging",
            json!({"view":"sources","resultId":rid01,"cutoffDate":"2026-12-31","code":"1122","party":"客户甲","all":true}),
            &job,
        )
        .unwrap();
    assert_eq!(all_src01["rows"].as_array().unwrap().len(), 2, "{all_src01}");
    assert_eq!(all_src01["pages"], json!([{"index":0,"returned":2}]), "{all_src01}");
    dump("01_sources_all.json", &all_src01);
    let desk01 = 五阶移入桌面(s01);
    let xlsx01 = check_dir.join("01_桌面导出.xlsx");
    let ex01 = aging_export_task(
        &desk01,
        &json!({"jobId":"夹具01","path":xlsx01,"resultId":rid01,"cutoffDate":"2026-12-31"}),
    )
    .unwrap();
    assert_eq!(ex01["path"], json!(xlsx01));
    crate::aging::excel::verify_workbook_bytes(&std::fs::read(&xlsx01).unwrap()).unwrap();
    drop(desk01);
    五阶无旁日志(&p01);

    // 02 分户 1025 已保存：覆盖分页边界 512/513/1025 与大批量导出。
    let p02 = root.join("账套_02_分户1025_已保存.auditbook");
    assert!(!p02.exists(), "夹具目录应为新目录：{}", p02.display());
    五阶分户账(&p02, 1025);
    let mut s02 = Session {
        path: p02.clone(),
        db: Some(db::open(&p02).unwrap()),
        ..Default::default()
    };
    s02.act(
        "agingSettings",
        json!({"startDate":"2026-01-01","cutoffDate":"2026-06-30",
            "limitsDays":[365],"includeBills":false}),
        &job,
    )
    .unwrap();
    let calc02 = s02.act("agingCalculate", json!({}), &job).unwrap();
    assert_eq!(calc02["saved"], true, "{calc02}");
    let rid02 = calc02["resultId"].as_str().unwrap().to_owned();
    let st02 = s02.act("aging", json!({"view":"status"}), &job).unwrap();
    assert_eq!(st02["state"], "ready", "{st02}");
    dump("02_status.json", &st02);
    let page02 = s02
        .act(
            "aging",
            json!({"view":"parties","resultId":rid02,"cutoffDate":"2026-06-30","full":false}),
            &job,
        )
        .unwrap();
    assert_eq!(page02["total"], 1025, "{page02}");
    assert_eq!(page02["rows"].as_array().unwrap().len(), 512);
    let all02 = s02
        .act(
            "aging",
            json!({"view":"parties","resultId":rid02,"cutoffDate":"2026-06-30","full":true}),
            &job,
        )
        .unwrap();
    assert_eq!(all02["rows"].as_array().unwrap().len(), 1025);
    assert_eq!(
        all02["pages"],
        json!([{"index":0,"returned":512},{"index":512,"returned":512},{"index":1024,"returned":1}])
    );
    dump("02_parties_all.json", &all02);
    let desk02 = 五阶移入桌面(s02);
    let xlsx02 = check_dir.join("02_桌面导出.xlsx");
    let ex02 = aging_export_task(
        &desk02,
        &json!({"jobId":"夹具02","path":xlsx02,"resultId":rid02,"cutoffDate":"2026-06-30"}),
    )
    .unwrap();
    assert_eq!(ex02["path"], json!(xlsx02));
    crate::aging::excel::verify_workbook_bytes(&std::fs::read(&xlsx02).unwrap()).unwrap();
    drop(desk02);
    五阶无旁日志(&p02);

    // 03 未计算：已导账并保存计算条件，但尚无账龄结果。
    let p03 = root.join("账套_03_未计算.auditbook");
    assert!(!p03.exists(), "夹具目录应为新目录：{}", p03.display());
    五阶导入(
        &p03,
        "科目编码,期初余额,累计借方,累计贷方,期末余额\n1122,0,100,0,100\n6001,0,0,100,-100",
        "公司,账簿,期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户\n\
         甲,主,202606,2026-06-01,记,1,1122,应收账款,销售甲,60,,甲\n\
         甲,主,202606,2026-06-01,记,1,1122,应收账款,销售乙,40,,乙\n\
         甲,主,202606,2026-06-01,记,1,6001,主营业务收入,销售,,100,",
    );
    let mut s03 = Session {
        path: p03.clone(),
        db: Some(db::open(&p03).unwrap()),
        ..Default::default()
    };
    s03.act(
        "agingSettings",
        json!({"startDate":"2026-01-01","cutoffDate":"2026-12-31",
            "limitsDays":[365,1095],"includeBills":false}),
        &job,
    )
    .unwrap();
    let st03 = s03.act("aging", json!({"view":"status"}), &job).unwrap();
    assert_eq!(st03["state"], "not_calculated", "{st03}");
    assert_eq!(st03["resultId"], Value::Null);
    dump("03_status.json", &st03);
    drop(s03);
    五阶无旁日志(&p03);

    // 04 核实记录：计算产生真实待核实候选，保存人工判断后清空，再重算保留记录。
    let p04 = root.join("账套_04_核实记录.auditbook");
    assert!(!p04.exists(), "夹具目录应为新目录：{}", p04.display());
    五阶导入(&p04, 五阶待核实余额, 五阶待核实序时);
    let mut s04 = Session {
        path: p04.clone(),
        db: Some(db::open(&p04).unwrap()),
        ..Default::default()
    };
    s04.act(
        "agingSettings",
        json!({"startDate":"2026-01-01","cutoffDate":"2026-12-31",
            "limitsDays":[365,1095],"includeBills":false}),
        &job,
    )
    .unwrap();
    let calc04 = s04.act("agingCalculate", json!({}), &job).unwrap();
    assert_eq!(calc04["saved"], true, "{calc04}");
    let rv04 = s04.act("aging", json!({"view":"reviews"}), &job).unwrap();
    let pid04 = rv04["pending"][0]["id"].as_str().expect("应有真实待核实候选").to_owned();
    s04.act(
        "agingReview",
        json!({"id":pid04,"decision":"退回待核实","basis":"补充凭据后按原挂账日确认","cutoffDate":"2026-12-31"}),
        &job,
    )
    .unwrap();
    let st04_cleared = s04.act("aging", json!({"view":"status"}), &job).unwrap();
    assert_eq!(st04_cleared["state"], "not_calculated", "{st04_cleared}");
    let calc04b = s04.act("agingCalculate", json!({}), &job).unwrap();
    assert_eq!(calc04b["saved"], true, "{calc04b}");
    let st04 = s04.act("aging", json!({"view":"status"}), &job).unwrap();
    assert_eq!(st04["state"], "ready", "{st04}");
    let rv04b = s04.act("aging", json!({"view":"reviews"}), &job).unwrap();
    assert_eq!(rv04b["records"].as_array().unwrap().len(), 1, "{rv04b}");
    dump("04_status.json", &st04);
    dump("04_reviews.json", &rv04b);
    drop(s04);
    五阶无旁日志(&p04);

    // 05 多截止日：同一账套保存两个截止日的结果，各日可分别查询与导出。
    let p05 = root.join("账套_05_多截止日.auditbook");
    assert!(!p05.exists(), "夹具目录应为新目录：{}", p05.display());
    五阶导入(&p05, 五阶真实余额, 五阶真实序时);
    let mut s05 = Session {
        path: p05.clone(),
        db: Some(db::open(&p05).unwrap()),
        ..Default::default()
    };
    s05.act(
        "agingSettings",
        json!({"startDate":"2026-01-01","cutoffDate":"2026-12-31",
            "limitsDays":[180,365,730],"includeBills":false}),
        &job,
    )
    .unwrap();
    let calc05 = s05
        .act(
            "agingCalculate",
            json!({"startDate":"2026-01-01","cutoffDates":["2026-06-30","2026-12-31"],
                "limitsDays":[180,365,730],"includeBills":false}),
            &job,
        )
        .unwrap();
    assert_eq!(calc05["saved"], true, "{calc05}");
    let rid05 = calc05["resultId"].as_str().unwrap().to_owned();
    let st05 = s05.act("aging", json!({"view":"status"}), &job).unwrap();
    assert_eq!(st05["state"], "ready", "{st05}");
    assert_eq!(st05["cutoffDates"], json!(["2026-06-30","2026-12-31"]));
    dump("05_status.json", &st05);
    for (day, tag, total) in [("2026-06-30", "0630", 1), ("2026-12-31", "1231", 2)] {
        let pv = s05
            .act(
                "aging",
                json!({"view":"parties","resultId":rid05,"cutoffDate":day}),
                &job,
            )
            .unwrap();
        assert_eq!(pv["total"], total, "{day} {pv}");
        dump(&format!("05_parties_{tag}.json"), &pv);
    }
    let desk05 = 五阶移入桌面(s05);
    for (day, tag) in [("2026-06-30", "0630"), ("2026-12-31", "1231")] {
        let xlsx = check_dir.join(format!("05_{tag}_桌面导出.xlsx"));
        let ex = aging_export_task(
            &desk05,
            &json!({"jobId":format!("夹具05{tag}"),"path":xlsx,"resultId":rid05,"cutoffDate":day}),
        )
        .unwrap();
        assert_eq!(ex["path"], json!(xlsx));
        crate::aging::excel::verify_workbook_bytes(&std::fs::read(&xlsx).unwrap()).unwrap();
    }
    drop(desk05);
    五阶无旁日志(&p05);

    // 06 预览：存在待核实候选，状态标预览且导出为预览稿。
    let p06 = root.join("账套_06_预览.auditbook");
    assert!(!p06.exists(), "夹具目录应为新目录：{}", p06.display());
    五阶导入(&p06, 五阶待核实余额, 五阶待核实序时);
    let mut s06 = Session {
        path: p06.clone(),
        db: Some(db::open(&p06).unwrap()),
        ..Default::default()
    };
    s06.act(
        "agingSettings",
        json!({"startDate":"2026-01-01","cutoffDate":"2026-12-31",
            "limitsDays":[365,1095],"includeBills":false}),
        &job,
    )
    .unwrap();
    let calc06 = s06.act("agingCalculate", json!({}), &job).unwrap();
    assert_eq!(calc06["saved"], true, "{calc06}");
    let rid06 = calc06["resultId"].as_str().unwrap().to_owned();
    let st06 = s06.act("aging", json!({"view":"status"}), &job).unwrap();
    assert_eq!(st06["state"], "ready", "{st06}");
    assert_eq!(st06["preview"], json!(true), "{st06}");
    assert_eq!(st06["exportable"], json!(false), "{st06}");
    assert!(st06["pendingCount"].as_u64().is_some_and(|n| n > 0), "{st06}");
    let pv06 = s06
        .act(
            "aging",
            json!({"view":"parties","resultId":rid06,"cutoffDate":"2026-12-31"}),
            &job,
        )
        .unwrap();
    assert_eq!(pv06["preview"], json!(true), "{pv06}");
    dump("06_status.json", &st06);
    dump("06_parties.json", &pv06);
    dump(
        "06_reviews.json",
        &s06.act("aging", json!({"view":"reviews"}), &job).unwrap(),
    );
    let desk06 = 五阶移入桌面(s06);
    let xlsx06 = check_dir.join("06_预览_桌面导出.xlsx");
    let ex06 = aging_export_task(
        &desk06,
        &json!({"jobId":"夹具06","path":xlsx06,"resultId":rid06,"cutoffDate":"2026-12-31"}),
    )
    .unwrap();
    assert_eq!(ex06["path"], json!(xlsx06));
    crate::aging::excel::verify_workbook_bytes(&std::fs::read(&xlsx06).unwrap()).unwrap();
    drop(desk06);
    五阶无旁日志(&p06);

    // 07 期初：分户期初余额有实际分配行，期初视图、分户查询与导出均可用。
    let p07 = root.join("账套_07_期初余额.auditbook");
    assert!(!p07.exists(), "夹具目录应为新目录：{}", p07.display());
    {
        let mut c = db::open(&p07).unwrap();
        let mut b = Batch::new(
            &c,
            vec![
                账表(
                    "科目余额表.csv",
                    "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n\
                     202601,1122,应收账款,100,20,,120",
                ),
                账表(
                    "辅助余额.csv",
                    "期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额\n\
                     202601,1122,应收账款,客户甲,100,,,100",
                ),
                账表(
                    "序时账.csv",
                    "期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户\n\
                     202601,2026-01-10,记,1,1122,应收账款,赊销,20,,客户甲\n\
                     202601,2026-01-10,记,1,6001,主营业务收入,销售,,20,",
                ),
            ],
        )
        .unwrap();
        b.preview(&mut c).unwrap();
        b.commit(&mut c, "更新").unwrap();
    }
    let mut s07 = Session {
        path: p07.clone(),
        db: Some(db::open(&p07).unwrap()),
        ..Default::default()
    };
    s07.act(
        "agingSettings",
        json!({"startDate":"2026-01-01","cutoffDate":"2026-01-31",
            "limitsDays":[30,60],"includeBills":false}),
        &job,
    )
    .unwrap();
    let calc07 = s07.act("agingCalculate", json!({}), &job).unwrap();
    assert_eq!(calc07["saved"], true, "{calc07}");
    let rid07 = calc07["resultId"].as_str().unwrap().to_owned();
    let st07 = s07.act("aging", json!({"view":"status"}), &job).unwrap();
    assert_eq!(st07["state"], "ready", "{st07}");
    assert_eq!(st07["limitsDays"], json!([30, 60]), "{st07}");
    let op07 = s07.act("aging", json!({"view":"opening"}), &job).unwrap();
    assert_eq!(op07["limitsDays"], json!([30, 60]), "{op07}");
    assert!(
        !op07["rows"].as_array().unwrap().is_empty(),
        "期初视图应有实际分户期初行：{op07}"
    );
    dump("07_status.json", &st07);
    dump("07_opening.json", &op07);
    let pv07 = s07
        .act(
            "aging",
            json!({"view":"parties","resultId":rid07,"cutoffDate":"2026-01-31"}),
            &job,
        )
        .unwrap();
    assert_eq!(pv07["total"], 1, "{pv07}");
    dump("07_parties.json", &pv07);
    let desk07 = 五阶移入桌面(s07);
    let xlsx07 = check_dir.join("07_桌面导出.xlsx");
    let ex07 = aging_export_task(
        &desk07,
        &json!({"jobId":"夹具07","path":xlsx07,"resultId":rid07,"cutoffDate":"2026-01-31"}),
    )
    .unwrap();
    assert_eq!(ex07["path"], json!(xlsx07));
    crate::aging::excel::verify_workbook_bytes(&std::fs::read(&xlsx07).unwrap()).unwrap();
    drop(desk07);
    五阶无旁日志(&p07);
}

// 第五阶段：旧结果编号过期（重设条件并重算后旧号拒绝查询与导出）、
// 跨请求试算编号失效，以及同请求真实试算读取与试算导出。
#[test]
fn 五阶_过期旧号与跨请求试算编号拒绝() {
    let path = 建账导入应收("五阶过期旧号");
    let job = Desk::default();
    let dir = 五阶唯一目录("过期旧号");
    std::fs::create_dir_all(&dir).unwrap();
    let mut desk = Session {
        path: path.clone(),
        db: Some(db::open(&path).unwrap()),
        ..Default::default()
    };
    desk.act(
        "agingSettings",
        json!({"startDate":"2026-01-01","cutoffDate":"2026-12-31",
            "limitsDays":[180,365,730],"includeBills":false}),
        &job,
    )
    .unwrap();
    let c1 = desk.act("agingCalculate", json!({}), &job).unwrap();
    let rid1 = c1["resultId"].as_str().unwrap().to_owned();
    drop(desk);
    let desk_cli = Desk::default();
    let mut cs = cli::open_session(&path).unwrap();
    let mut st = cli::StepState::default();
    let first = cli::run_one_step(&mut cs, &mut st, &desk_cli, &json!({"op": "aging", "a": {
        "view": "parties", "resultId": rid1, "cutoffDate": "2026-12-31"
    }}));
    assert_eq!(first["ok"], true, "{first}");
    let old_xlsx = dir.join("旧号_CLI导出.xlsx");
    let old_ex = cli::run_one_step(&mut cs, &mut st, &desk_cli, &json!({"op": "export", "a": {
        "path": old_xlsx.to_string_lossy(), "aging": {"resultId": rid1, "cutoffDate": "2026-12-31"}
    }}));
    assert_eq!(old_ex["ok"], true, "{old_ex}");
    assert!(old_xlsx.is_file(), "旧号在有效期内应可导出");
    drop(cs);
    // 桌面改条件保存并重算：旧号过期，新号生效。
    let mut desk = Session {
        path: path.clone(),
        db: Some(db::open(&path).unwrap()),
        ..Default::default()
    };
    desk.act(
        "agingSettings",
        json!({"startDate":"2026-01-01","cutoffDate":"2026-11-30",
            "limitsDays":[90,180],"includeBills":false}),
        &job,
    )
    .unwrap();
    let cleared = desk.act("aging", json!({"view": "status"}), &job).unwrap();
    assert_eq!(cleared["state"], "not_calculated", "{cleared}");
    let c2 = desk.act("agingCalculate", json!({}), &job).unwrap();
    let rid2 = c2["resultId"].as_str().unwrap().to_owned();
    assert_ne!(rid1, rid2, "改条件重算应生成新结果编号");
    drop(desk);
    let before = std::fs::read(&path).unwrap();
    let mut cs = cli::open_session(&path).unwrap();
    let mut st = cli::StepState::default();
    let status = cli::run_one_step(&mut cs, &mut st, &desk_cli, &json!({"op": "aging", "a": {"view": "status"}}));
    assert_eq!(status["ok"], true, "{status}");
    assert_eq!(status["data"]["resultId"], rid2.as_str());
    let old_query = cli::run_one_step(&mut cs, &mut st, &desk_cli, &json!({"op": "aging", "a": {
        "view": "parties", "resultId": rid1, "cutoffDate": "2026-12-31"
    }}));
    assert_eq!(old_query["ok"], false, "{old_query}");
    assert!(old_query["error"].as_str().unwrap_or("").contains("不符或已失效"), "{old_query}");
    let new_query = cli::run_one_step(&mut cs, &mut st, &desk_cli, &json!({"op": "aging", "a": {
        "view": "parties", "resultId": rid2, "cutoffDate": "2026-11-30"
    }}));
    assert_eq!(new_query["ok"], true, "{new_query}");
    let stale_xlsx = dir.join("过期旧号_CLI导出.xlsx");
    let old_export = cli::run_one_step(&mut cs, &mut st, &desk_cli, &json!({"op": "export", "a": {
        "path": stale_xlsx.to_string_lossy(), "aging": {"resultId": rid1, "cutoffDate": "2026-12-31"}
    }}));
    assert_eq!(old_export["ok"], false, "{old_export}");
    assert!(old_export["error"].as_str().unwrap_or("").contains("不符或已失效"), "{old_export}");
    assert!(!stale_xlsx.exists(), "过期编号拒绝后不得生成文件");
    let new_xlsx = dir.join("新号_CLI导出.xlsx");
    let new_export = cli::run_one_step(&mut cs, &mut st, &desk_cli, &json!({"op": "export", "a": {
        "path": new_xlsx.to_string_lossy(), "aging": {"resultId": rid2, "cutoffDate": "2026-11-30"}
    }}));
    assert_eq!(new_export["ok"], true, "{new_export}");
    assert!(new_xlsx.is_file(), "新号应可导出");
    crate::aging::excel::verify_workbook_bytes(&std::fs::read(&new_xlsx).unwrap()).unwrap();
    // 跨请求试算：上一次请求的试算编号与结果不能在下一请求使用。
    let mut st_old = cli::StepState::default();
    let tr1 = cli::run_one_step(&mut cs, &mut st_old, &desk_cli, &json!({"op": "agingTrial", "a": {
        "startDate": "2026-01-01", "cutoffDate": "2026-11-30",
        "limitsDays": [90, 180], "includeBills": false
    }}));
    assert_eq!(tr1["ok"], true, "{tr1}");
    let trial_id_old = tr1["data"]["resultId"].as_str().unwrap().to_owned();
    let mut st_new = cli::StepState::default();
    let leaked = cli::run_one_step(&mut cs, &mut st_new, &desk_cli, &json!({"op": "aging", "a": {
        "source": "trial", "view": "status"
    }}));
    assert_eq!(leaked["ok"], false, "{leaked}");
    assert!(leaked["error"].as_str().unwrap_or("").contains("没有可用的临时试算结果"), "{leaked}");
    let tr2 = cli::run_one_step(&mut cs, &mut st_new, &desk_cli, &json!({"op": "agingTrial", "a": {
        "startDate": "2026-01-01", "cutoffDate": "2026-11-30",
        "limitsDays": [90, 180], "includeBills": false
    }}));
    assert_eq!(tr2["ok"], true, "{tr2}");
    let trial_id_new = tr2["data"]["resultId"].as_str().unwrap().to_owned();
    let same_read = cli::run_one_step(&mut cs, &mut st_new, &desk_cli, &json!({"op": "aging", "a": {
        "source": "trial", "view": "status"
    }}));
    assert_eq!(same_read["ok"], true, "{same_read}");
    assert_eq!(same_read["data"]["resultId"], trial_id_new.as_str());
    if trial_id_old != trial_id_new {
        let stale_trial = cli::run_one_step(&mut cs, &mut st_new, &desk_cli, &json!({"op": "aging", "a": {
            "source": "trial", "view": "status", "resultId": trial_id_old
        }}));
        assert_eq!(stale_trial["ok"], false, "{stale_trial}");
        assert!(stale_trial["error"].as_str().unwrap_or("").contains("试算结果编号不符"), "{stale_trial}");
        let stale_trial_xlsx = dir.join("过期试算号_CLI导出.xlsx");
        let stale_trial_ex = cli::run_one_step(&mut cs, &mut st_new, &desk_cli, &json!({"op": "export", "a": {
            "path": stale_trial_xlsx.to_string_lossy(),
            "aging": {"resultId": trial_id_old, "trial": true}
        }}));
        assert_eq!(stale_trial_ex["ok"], false, "{stale_trial_ex}");
        assert!(stale_trial_ex["error"].as_str().unwrap_or("").contains("试算结果编号不符"), "{stale_trial_ex}");
        assert!(!stale_trial_xlsx.exists());
    }
    let trial_xlsx = dir.join("同请求试算_CLI导出.xlsx");
    let trial_ex = cli::run_one_step(&mut cs, &mut st_new, &desk_cli, &json!({"op": "export", "a": {
        "path": trial_xlsx.to_string_lossy(),
        "aging": {"resultId": trial_id_new, "trial": true}
    }}));
    assert_eq!(trial_ex["ok"], true, "{trial_ex}");
    assert_eq!(trial_ex["data"]["trial"], json!(true));
    crate::aging::excel::verify_workbook_bytes(&std::fs::read(&trial_xlsx).unwrap()).unwrap();
    drop(cs);
    let after = std::fs::read(&path).unwrap();
    assert_eq!(before, after, "查询、过期号拒绝与试算导出均不得改变账套文件");
}

// 第五阶段：CLI 期初分档列标签与页面/查询视图同源（空上限一档“不限账龄”，默认六档用年）。
#[test]
fn 五阶_CLI期初分档标签与页面一致() {
    let path = 建账导入应收("五阶标签一致");
    let mut cs = cli::open_session(&path).unwrap();
    let desk = Desk::default();
    let mut st = cli::StepState::default();
    let one = cli::run_one_step(&mut cs, &mut st, &desk, &json!({"op": "agingTrial", "a": {
        "startDate": "2026-01-01", "cutoffDate": "2026-12-31",
        "limitsDays": [], "includeBills": false
    }}));
    assert_eq!(one["ok"], true, "{one}");
    let op_one = cli::run_one_step(&mut cs, &mut st, &desk, &json!({"op": "aging", "a": {
        "source": "trial", "view": "opening"
    }}));
    assert_eq!(op_one["ok"], true, "{op_one}");
    let cols: Vec<String> = op_one["data"]["cols"].as_array().unwrap().iter()
        .map(|v| v.as_str().unwrap().to_string()).collect();
    assert_eq!(cols[0], "科目编码");
    assert_eq!(cols[cols.len() - 1], "期初依据");
    assert_eq!(&cols[5..cols.len() - 1], &["不限账龄".to_string()], "{cols:?}");
    assert!(cols.iter().all(|c| !c.contains("0天以上")), "{cols:?}");
    let p_one = cli::run_one_step(&mut cs, &mut st, &desk, &json!({"op": "aging", "a": {
        "source": "trial", "view": "parties"
    }}));
    assert_eq!(p_one["ok"], true, "{p_one}");
    assert_eq!(p_one["data"]["bandLabels"], json!(["不限账龄"]));
    let six = cli::run_one_step(&mut cs, &mut st, &desk, &json!({"op": "agingTrial", "a": {
        "startDate": "2026-01-01", "cutoffDate": "2026-12-31", "includeBills": false
    }}));
    assert_eq!(six["ok"], true, "{six}");
    let op_six = cli::run_one_step(&mut cs, &mut st, &desk, &json!({"op": "aging", "a": {
        "source": "trial", "view": "opening"
    }}));
    assert_eq!(op_six["ok"], true, "{op_six}");
    let cols6: Vec<String> = op_six["data"]["cols"].as_array().unwrap().iter()
        .map(|v| v.as_str().unwrap().to_string()).collect();
    let want_six = ["1年以内", "1–2年", "2–3年", "3–4年", "4–5年", "5年以上"];
    assert_eq!(&cols6[5..cols6.len() - 1], &want_six.map(str::to_string), "{cols6:?}");
    let p_six = cli::run_one_step(&mut cs, &mut st, &desk, &json!({"op": "aging", "a": {
        "source": "trial", "view": "parties"
    }}));
    assert_eq!(p_six["ok"], true, "{p_six}");
    assert_eq!(p_six["data"]["bandLabels"], json!(want_six));
}

fn 五阶相位钩子(
    phase: &'static str,
    reached: std::sync::mpsc::Sender<()>,
    release: std::sync::mpsc::Receiver<()>,
) {
    super::TEST_PHASE_HOOK.with(|h| {
        *h.borrow_mut() = Some(Box::new(move |p| {
            if p == phase {
                let _ = reached.send(());
                let _ = release.recv();
            }
        }));
    });
}

// 五阶发布互斥1：账龄导出写盘、同步、回读全程不持主会话锁，普通查询可同时进行；
// 目标文件只在最终短锁发布后才出现。
#[test]
fn 五阶_导出写盘主锁外普通查询不阻塞() {
    let path = 建账导入应收("五阶写盘锁外");
    let desk = 桌面任务(&path, 1);
    let calc = aging_calculate_task(
        &desk,
        &json!({
            "jobId":"aging:calc:tab1",
            "startDate":"2026-01-01",
            "cutoffDate":"2026-12-31",
            "limitsDays":[365,1095],
            "includeBills":false
        }),
    )
    .unwrap();
    assert_eq!(calc["saved"], true, "{calc}");
    let rid = calc["resultId"].as_str().unwrap().to_owned();
    let dir = 五阶唯一目录("写盘锁外导出");
    let target = dir.join("写盘锁外.xlsx");
    let (reached_tx, reached_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let args = json!({
        "jobId":"aging:export:tab1",
        "path":target,
        "resultId":rid,
        "cutoffDate":"2026-12-31"
    });
    let out = std::thread::scope(|scope| {
        let handle = scope.spawn(|| {
            五阶相位钩子("before_publish", reached_tx, release_rx);
            aging_export_task(&desk, &args)
        });
        reached_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("导出须完成写盘与回读并到达发布前");
        assert!(!target.exists(), "发布前目标文件不得出现");
        assert!(
            std::fs::read_dir(&dir).unwrap().any(|e| {
                e.unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".ledger-")
            }),
            "写盘阶段应已留下本次临时文件"
        );
        // 写盘/同步/回读期间主会话锁必须可用，真实普通查询直接完成。
        let info = {
            let mut session = desk
                .inner
                .try_lock()
                .expect("写盘、同步与回读期间不得占用主会话锁");
            session.act("info", json!({}), &desk).unwrap()
        };
        assert!(info.is_object(), "{info}");
        let status = desk
            .inner
            .lock()
            .unwrap()
            .act("aging", json!({"view":"status"}), &desk)
            .unwrap();
        assert_eq!(status["resultId"], rid.as_str());
        release_tx.send(()).unwrap();
        handle.join().unwrap()
    });
    let out = out.unwrap();
    assert_eq!(out["path"], json!(target));
    let bytes = std::fs::read(&target).unwrap();
    crate::aging::excel::verify_workbook_bytes(&bytes).unwrap();
    assert!(五阶无临时残留(&dir));
    assert!(desk.aging_jobs.lock().unwrap().is_empty());
}

// 五阶发布互斥2：取消、同号替换、结果重导都不发布过期文件；原同号任务不误杀；
// 最终发布短锁与取消真正互斥。
#[test]
fn 五阶_导出取消同号替换并发重导不发布() {
    use std::sync::atomic::Ordering::SeqCst;
    let path = 建账导入应收("五阶导出互斥");
    let desk = 桌面任务(&path, 1);
    let calc = aging_calculate_task(
        &desk,
        &json!({
            "jobId":"aging:calc:base",
            "startDate":"2026-01-01",
            "cutoffDate":"2026-12-31",
            "limitsDays":[365,1095],
            "includeBills":false
        }),
    )
    .unwrap();
    let rid = calc["resultId"].as_str().unwrap().to_owned();
    let dir = 五阶唯一目录("导出互斥");

    // （1）发布前取消：不发布、无临时残留；同页签原任务不被误停。
    let target1 = dir.join("取消.xlsx");
    let (orig, _) = desk.export_job(&json!("tab-c")).unwrap();
    let orig_before = orig.load(SeqCst);
    let (reached_tx, reached_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let args1 = json!({
        "jobId":"aging:export:tab-c",
        "path":target1,
        "resultId":rid,
        "cutoffDate":"2026-12-31"
    });
    let res1 = std::thread::scope(|scope| {
        let handle = scope.spawn(|| {
            五阶相位钩子("before_publish", reached_tx, release_rx);
            aging_export_task(&desk, &args1)
        });
        reached_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("导出须到达发布前");
        desk.cancel(Some(json!("aging:export:tab-c")));
        assert_eq!(
            orig.load(SeqCst),
            orig_before,
            "取消账龄任务不得误停同页签原任务"
        );
        assert_eq!(
            desk.aging_jobs
                .lock()
                .unwrap()
                .get("aging:export:tab-c")
                .unwrap()
                .load(SeqCst),
            1
        );
        release_tx.send(()).unwrap();
        handle.join().unwrap()
    });
    match res1 {
        Ok(v) => assert_eq!(v, Value::Null, "取消导出应返回空结果"),
        Err(e) => assert!(format!("{e:#}").contains("取消"), "{e:#}"),
    }
    assert!(!target1.exists(), "取消后不得发布目标文件");
    assert!(五阶无临时残留(&dir));
    assert!(desk.aging_jobs.lock().unwrap().is_empty());

    // （2）同号替换：新任务完成并发布，旧任务恢复后不得再发布旧目标。
    let target_a = dir.join("同号旧.xlsx");
    let target_b = dir.join("同号新.xlsx");
    let (reached_tx, reached_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let args_a = json!({
        "jobId":"aging:export:tab-b",
        "path":target_a,
        "resultId":rid,
        "cutoffDate":"2026-12-31"
    });
    let res_a = std::thread::scope(|scope| {
        let handle = scope.spawn(|| {
            五阶相位钩子("before_publish", reached_tx, release_rx);
            aging_export_task(&desk, &args_a)
        });
        reached_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("旧任务须到达发布前");
        let newer = aging_export_task(
            &desk,
            &json!({
                "jobId":"aging:export:tab-b",
                "path":target_b,
                "resultId":rid,
                "cutoffDate":"2026-12-31"
            }),
        )
        .unwrap();
        assert_eq!(newer["path"], json!(target_b));
        release_tx.send(()).unwrap();
        handle.join().unwrap()
    });
    match res_a {
        Ok(v) => assert_eq!(v, Value::Null, "被同号新任务取代的旧任务不得报成功"),
        Err(e) => {
            let msg = format!("{e:#}");
            assert!(msg.contains("取消") || msg.contains("取代"), "{msg}");
        }
    }
    assert!(!target_a.exists(), "被替换的旧任务不得发布旧目标");
    assert!(target_b.is_file(), "同号新任务应正常发布");
    crate::aging::excel::verify_workbook_bytes(&std::fs::read(&target_b).unwrap()).unwrap();
    assert!(五阶无临时残留(&dir));
    assert!(desk.aging_jobs.lock().unwrap().is_empty());

    // （3）并发重导：旧结果导出等待期间结果已重算，旧目标不得发布，新结果导出成功。
    let target_old = dir.join("重导旧.xlsx");
    let target_new = dir.join("重导新.xlsx");
    let (reached_tx, reached_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let args_old = json!({
        "jobId":"aging:export:tab-r",
        "path":target_old,
        "resultId":rid,
        "cutoffDate":"2026-12-31"
    });
    let res_old = std::thread::scope(|scope| {
        let handle = scope.spawn(|| {
            五阶相位钩子("before_publish", reached_tx, release_rx);
            aging_export_task(&desk, &args_old)
        });
        reached_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("旧结果导出须到达发布前");
        let calc2 = aging_calculate_task(
            &desk,
            &json!({
                "jobId":"aging:calc:tab-r",
                "startDate":"2026-01-01",
                "cutoffDate":"2026-12-31",
                "limitsDays":[365,1095],
                "includeBills":false
            }),
        )
        .unwrap();
        assert_eq!(calc2["saved"], true, "{calc2}");
        let rid2 = calc2["resultId"].as_str().unwrap().to_owned();
        assert_ne!(rid2, rid, "重算应产生新结果编号");
        let newer = aging_export_task(
            &desk,
            &json!({
                "jobId":"aging:export:tab-r2",
                "path":target_new,
                "resultId":rid2,
                "cutoffDate":"2026-12-31"
            }),
        )
        .unwrap();
        assert_eq!(newer["path"], json!(target_new));
        release_tx.send(()).unwrap();
        handle.join().unwrap()
    });
    let msg = format!("{:#}", res_old.unwrap_err());
    assert!(msg.contains("结果已变化") || msg.contains("取消"), "{msg}");
    assert!(!target_old.exists(), "结果已重算时旧导出不得发布");
    assert!(target_new.is_file(), "新结果导出应发布");
    crate::aging::excel::verify_workbook_bytes(&std::fs::read(&target_new).unwrap()).unwrap();
    assert!(五阶无临时残留(&dir));
    assert!(desk.aging_jobs.lock().unwrap().is_empty());

    // （4）发布短锁：持锁复核期间取消须等待，不能在复核与发布之间插入；发布后取消不影响成功结果。
    let rid2 = {
        let s = desk.inner.lock().unwrap();
        let db = s.db.as_ref().unwrap();
        crate::aging::store::read_header(db).unwrap().unwrap().id
    };
    let target_l = dir.join("发布短锁.xlsx");
    let (reached_tx, reached_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let args_l = json!({
        "jobId":"aging:export:tab-l",
        "path":target_l,
        "resultId":rid2,
        "cutoffDate":"2026-12-31"
    });
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            五阶相位钩子("before_publish_locked", reached_tx, release_rx);
            aging_export_task(&desk, &args_l)
        });
        reached_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("导出须进入发布短锁");
        assert!(!target_l.exists(), "短锁复核期间不得已发布");
        assert!(desk.gate.try_lock().is_err(), "发布短锁须持有账龄互斥锁");
        assert!(desk.inner.try_lock().is_err(), "发布短锁须持有主会话锁");
        let cancel_handle = scope.spawn(|| {
            let _ = started_tx.send(());
            desk.cancel(Some(json!("aging:export:tab-l")));
            let _ = done_tx.send(());
        });
        started_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        assert!(
            matches!(
                done_rx.try_recv(),
                Err(std::sync::mpsc::TryRecvError::Empty)
            ),
            "发布短锁持锁期间取消不得越过复核与发布"
        );
        release_tx.send(()).unwrap();
        let out = worker.join().unwrap().unwrap();
        assert_eq!(out["path"], json!(target_l));
        cancel_handle.join().unwrap();
        done_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
    });
    assert!(target_l.is_file());
    crate::aging::excel::verify_workbook_bytes(&std::fs::read(&target_l).unwrap()).unwrap();
    assert!(五阶无临时残留(&dir));
    assert!(desk.aging_jobs.lock().unwrap().is_empty());
}

// 五阶发布互斥3：计算保存的最终检查与发布持有同一把账龄互斥锁；
// 取消或同号新任务只能排在已开始的保存之后，旧令牌作废且不能迟到覆盖。
#[test]
fn 五阶_计算发布取消替换互斥不迟到覆盖() {
    use std::sync::atomic::Ordering::SeqCst;
    let path = 建账导入应收("五阶计算互斥");
    let desk = 桌面任务(&path, 1);
    let req = json!({
        "startDate":"2026-01-01",
        "cutoffDate":"2026-12-31",
        "limitsDays":[365,1095],
        "includeBills":false
    });
    let base = {
        let s = desk.inner.lock().unwrap();
        let db = s.db.as_ref().unwrap();
        crate::aging::store::read_header(db).unwrap().map(|h| h.id)
    };
    let key = "aging:calc:tab-lock".to_string();
    let token = desk.aging_register(&key).unwrap();
    let started = token.load(SeqCst);
    let token_for_worker = token.clone();
    let key_for_worker = key.clone();
    let (reached_tx, reached_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let (started_cancel_tx, started_cancel_rx) = std::sync::mpsc::channel();
    let (done_cancel_tx, done_cancel_rx) = std::sync::mpsc::channel();
    let (started_reg_tx, started_reg_rx) = std::sync::mpsc::channel();
    let (done_reg_tx, done_reg_rx) = std::sync::mpsc::channel();
    let (token_tx, token_rx) = std::sync::mpsc::channel();
    let saved = std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            五阶相位钩子("commit_before_publish", reached_tx, release_rx);
            let cancelled = || token_for_worker.load(SeqCst) != started;
            let conn = {
                let s = desk.inner.lock().unwrap();
                open_read_snapshot(&s.path).unwrap()
            };
            let mut out =
                crate::aging::calculate_typed_cancellable(&conn, &req, &cancelled).unwrap();
            drop(conn);
            aging_commit_result(
                &desk,
                &req,
                &key_for_worker,
                &token_for_worker,
                &path,
                1,
                base,
                &mut out,
                &cancelled,
            )
        });
        reached_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("计算保存须进入发布短锁");
        assert!(desk.gate.try_lock().is_err(), "计算发布须持有账龄互斥锁");
        assert!(desk.inner.try_lock().is_err(), "计算发布须持有主会话锁");
        let cancel_handle = scope.spawn(|| {
            let _ = started_cancel_tx.send(());
            desk.cancel(Some(json!("aging:calc:tab-lock")));
            let _ = done_cancel_tx.send(());
        });
        let reg_handle = scope.spawn(|| {
            let _ = started_reg_tx.send(());
            let next = desk.aging_register("aging:calc:tab-lock").unwrap();
            let _ = token_tx.send(next);
            let _ = done_reg_tx.send(());
        });
        started_cancel_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        started_reg_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        assert!(
            matches!(
                done_cancel_rx.try_recv(),
                Err(std::sync::mpsc::TryRecvError::Empty)
            ),
            "取消须等待已开始的保存发布"
        );
        assert!(
            matches!(
                done_reg_rx.try_recv(),
                Err(std::sync::mpsc::TryRecvError::Empty)
            ),
            "同号新任务须等待已开始的保存发布"
        );
        release_tx.send(()).unwrap();
        let saved = worker.join().unwrap().unwrap();
        cancel_handle.join().unwrap();
        reg_handle.join().unwrap();
        done_cancel_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        done_reg_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        let next = token_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        assert_ne!(Arc::as_ptr(&next), Arc::as_ptr(&token));
        assert!(
            token.load(SeqCst) >= 1,
            "保存完成后旧任务令牌须已作废，不得再保存"
        );
        assert!(!desk.aging_current(&key, &token));
        saved
    });
    assert_eq!(saved["saved"], true, "{saved}");
    let saved_id = saved["resultId"].as_str().unwrap().to_owned();
    let st = desk
        .inner
        .lock()
        .unwrap()
        .act("aging", json!({"view":"status"}), &desk)
        .unwrap();
    assert_eq!(st["state"], "ready", "{st}");
    assert_eq!(st["resultId"], saved_id.as_str());
}

// 五阶导出关账互斥1：原关闭/换账（持主会话锁后调取消，等待 writers 写锁）与
// 账龄导出写盘并发时不得死锁；限时证明原操作成功完成、旧导出不发布并清理临时文件，
// 原取消全部任务的语义与切账后的原查账功能保持不变。
#[test]
fn 五阶_原关闭与换账持锁顺序下账龄导出不死锁() {
    use std::sync::atomic::Ordering::SeqCst;
    use std::time::{Duration, Instant};
    let 限时 = Duration::from_secs(10);
    let 等令牌 = |desk: &Desk, key: &str| {
        let deadline = Instant::now() + 限时;
        loop {
            let hit = desk
                .aging_jobs
                .lock()
                .unwrap()
                .get(key)
                .is_some_and(|t| t.load(SeqCst) >= 1);
            if hit {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "原操作未在限时内进入取消等待，疑似持主会话锁时被导出死锁"
            );
            std::thread::yield_now();
        }
    };

    // （1）原关闭账套：ledger 持主会话锁调 act("close")，内部取消等待 writers 写锁。
    let path = 建账导入应收("五阶关账互斥");
    let desk = 桌面任务(&path, 1);
    let calc = aging_calculate_task(
        &desk,
        &json!({
            "jobId":"calc-close",
            "startDate":"2026-01-01",
            "cutoffDate":"2026-12-31",
            "limitsDays":[365,1095],
            "includeBills":false
        }),
    )
    .unwrap();
    assert_eq!(calc["saved"], true, "{calc}");
    let rid = calc["resultId"].as_str().unwrap().to_owned();
    let dir = 五阶唯一目录("关账互斥");
    let target = dir.join("关账前导出.xlsx");
    let key = "aging:export:tab-close";
    let (reached_tx, reached_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let (export_tx, export_rx) = std::sync::mpsc::channel();
    let desk_a = desk.clone();
    let args = json!({
        "jobId": key,
        "path": target,
        "resultId": rid,
        "cutoffDate": "2026-12-31"
    });
    let worker = std::thread::spawn(move || {
        五阶相位钩子("before_publish", reached_tx, release_rx);
        let r = aging_export_task(&desk_a, &args);
        let _ = export_tx.send(r.map_err(|e| format!("{e:#}")));
    });
    reached_rx
        .recv_timeout(限时)
        .expect("账龄导出须完成写盘并到达发布前钩子");
    assert!(!target.exists());
    assert!(五阶有临时文件(&dir), "发布前应存在本次导出的临时文件");
    let (orig, _) = desk.export_job(&json!("原任务")).unwrap();
    let orig_before = orig.load(SeqCst);
    let (holding_tx, holding_rx) = std::sync::mpsc::channel();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let desk_b = desk.clone();
    let closer = std::thread::spawn(move || {
        let mut session = desk_b.inner.lock().unwrap();
        let _ = holding_tx.send(());
        let r = session.act("close", json!({}), &desk_b);
        let closed = session.db.is_none();
        let rev = session.revision;
        let _ = done_tx.send((r.map(|_| closed).map_err(|e| format!("{e:#}")), rev));
    });
    holding_rx
        .recv_timeout(限时)
        .expect("关闭线程须先取得主会话锁");
    等令牌(&desk, key);
    assert!(
        desk.inner.try_lock().is_err(),
        "关闭线程须持主会话锁等待导出写盘"
    );
    assert!(
        matches!(
            done_rx.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ),
        "导出仍在写盘时关闭须等待 writers 写锁"
    );
    release_tx.send(()).unwrap();
    let (closed, rev) = done_rx
        .recv_timeout(限时)
        .expect("原关闭不得被账龄导出死锁");
    assert_eq!(closed.unwrap(), true, "关闭须成功完成");
    assert_eq!(rev, 2);
    assert_eq!(
        orig.load(SeqCst),
        orig_before + 1,
        "原关闭取消全部任务的语义保持不变"
    );
    let exported = export_rx
        .recv_timeout(限时)
        .expect("账龄导出须在关闭后限时结束");
    match exported {
        Ok(v) => assert_eq!(v, Value::Null, "被关闭取消的导出不得报成功：{v}"),
        Err(e) => assert!(e.contains("取消"), "{e}"),
    }
    worker.join().unwrap();
    closer.join().unwrap();
    assert!(!target.exists(), "关闭后不得发布旧导出目标");
    assert!(五阶无临时残留(&dir));
    assert!(desk.aging_jobs.lock().unwrap().is_empty());
    assert!(desk.inner.lock().unwrap().db.is_none());

    // （2）原换账（新建并切入另一账套）：同样在原取消等待 writers 写锁期间并发导出。
    let path2 = 建账导入应收("五阶换账互斥");
    let desk2 = 桌面任务(&path2, 1);
    let calc2 = aging_calculate_task(
        &desk2,
        &json!({
            "jobId":"calc-switch",
            "startDate":"2026-01-01",
            "cutoffDate":"2026-12-31",
            "limitsDays":[365,1095],
            "includeBills":false
        }),
    )
    .unwrap();
    assert_eq!(calc2["saved"], true, "{calc2}");
    let rid2 = calc2["resultId"].as_str().unwrap().to_owned();
    let dir2 = 五阶唯一目录("换账互斥");
    let target2 = dir2.join("换账前导出.xlsx");
    let key2 = "aging:export:tab-switch";
    let (reached_tx, reached_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let (export_tx, export_rx) = std::sync::mpsc::channel();
    let desk_a = desk2.clone();
    let args2 = json!({
        "jobId": key2,
        "path": target2,
        "resultId": rid2,
        "cutoffDate": "2026-12-31"
    });
    let worker = std::thread::spawn(move || {
        五阶相位钩子("before_publish", reached_tx, release_rx);
        let r = aging_export_task(&desk_a, &args2);
        let _ = export_tx.send(r.map_err(|e| format!("{e:#}")));
    });
    reached_rx
        .recv_timeout(限时)
        .expect("账龄导出须完成写盘并到达发布前钩子");
    assert!(!target2.exists());
    assert!(五阶有临时文件(&dir2), "发布前应存在本次导出的临时文件");
    let (orig, _) = desk2.export_job(&json!("原任务")).unwrap();
    let orig_before = orig.load(SeqCst);
    let newdir = 五阶唯一目录("换账新账套");
    let newdir_s = newdir.to_string_lossy().to_string();
    let expected_new = newdir.join("换入账.auditbook");
    let (holding_tx, holding_rx) = std::sync::mpsc::channel();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let desk_b = desk2.clone();
    let expected_for_thread = expected_new.clone();
    let switcher = std::thread::spawn(move || {
        let mut session = desk_b.inner.lock().unwrap();
        let _ = holding_tx.send(());
        let r = session.act(
            "new",
            json!({"dir": newdir_s, "name": "换入账"}),
            &desk_b,
        );
        let switched = session.path == expected_for_thread && session.db.is_some();
        let rev = session.revision;
        let _ = done_tx.send((r.map(|_| switched).map_err(|e| format!("{e:#}")), rev));
    });
    holding_rx
        .recv_timeout(限时)
        .expect("换账线程须先取得主会话锁");
    等令牌(&desk2, key2);
    assert!(
        desk2.inner.try_lock().is_err(),
        "换账线程须持主会话锁等待导出写盘"
    );
    assert!(
        matches!(
            done_rx.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ),
        "导出仍在写盘时换账须等待 writers 写锁"
    );
    release_tx.send(()).unwrap();
    let (switched, rev) = done_rx
        .recv_timeout(限时)
        .expect("原换账不得被账龄导出死锁");
    assert_eq!(switched.unwrap(), true, "换账须成功切入新账套");
    assert_eq!(rev, 2);
    assert_eq!(
        orig.load(SeqCst),
        orig_before + 1,
        "原换账取消全部任务的语义保持不变"
    );
    let exported = export_rx
        .recv_timeout(限时)
        .expect("账龄导出须在换账后限时结束");
    match exported {
        Ok(v) => assert_eq!(v, Value::Null, "被换账取消的导出不得报成功：{v}"),
        Err(e) => assert!(e.contains("取消"), "{e}"),
    }
    worker.join().unwrap();
    switcher.join().unwrap();
    assert!(!target2.exists(), "换账后不得发布旧导出目标");
    assert!(五阶无临时残留(&dir2));
    assert!(desk2.aging_jobs.lock().unwrap().is_empty());
    // 切账后的原查账只读入口立即可用，未被旧导出残留阻塞。
    let info = desk2
        .inner
        .lock()
        .unwrap()
        .act("info", json!({}), &desk2)
        .unwrap();
    assert_eq!(info["path"], json!(expected_new), "{info}");
}

// 五阶导出关账互斥2：原提交导入（持主会话锁调取消，等待 writers 写锁）与账龄导出
// 写盘并发时不得死锁；限时证明提交成功、旧结果清空、旧导出不发布，原任务取消语义不变。
#[test]
fn 五阶_原提交导入持锁顺序下账龄导出不死锁() {
    use std::sync::atomic::Ordering::SeqCst;
    use std::time::{Duration, Instant};
    let 限时 = Duration::from_secs(10);
    let path = 建账导入应收("五阶提交互斥");
    let desk = 桌面任务(&path, 1);
    let calc = aging_calculate_task(
        &desk,
        &json!({
            "jobId":"calc-commit",
            "startDate":"2026-01-01",
            "cutoffDate":"2026-12-31",
            "limitsDays":[365,1095],
            "includeBills":false
        }),
    )
    .unwrap();
    assert_eq!(calc["saved"], true, "{calc}");
    let rid = calc["resultId"].as_str().unwrap().to_owned();
    // 准备待提交的真实导入批次（与已有账龄结果并存，预先完成试算与预览）。
    {
        let mut s = desk.inner.lock().unwrap();
        let body = "公司,账簿,期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户\n\
            甲,主,202606,2026-06-01,记,1,1122,应收账款,销售,150,,甲\n\
            甲,主,202606,2026-06-01,记,1,6001,主营业务收入,销售,,150,";
        let cards = {
            let c = s.db.as_ref().unwrap();
            s.batch = Batch::new(c, vec![账表("序时账2.csv", body)]).unwrap();
            s.batch.cards.clone()
        };
        s.act("preview", json!({"cards":cards}), &desk).unwrap();
    }
    let dir = 五阶唯一目录("提交互斥");
    let target = dir.join("提交前导出.xlsx");
    let key = "aging:export:tab-commit";
    let (reached_tx, reached_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let (export_tx, export_rx) = std::sync::mpsc::channel();
    let desk_a = desk.clone();
    let args = json!({
        "jobId": key,
        "path": target,
        "resultId": rid,
        "cutoffDate": "2026-12-31"
    });
    let worker = std::thread::spawn(move || {
        五阶相位钩子("before_publish", reached_tx, release_rx);
        let r = aging_export_task(&desk_a, &args);
        let _ = export_tx.send(r.map_err(|e| format!("{e:#}")));
    });
    reached_rx
        .recv_timeout(限时)
        .expect("账龄导出须完成写盘并到达发布前钩子");
    assert!(!target.exists());
    assert!(五阶有临时文件(&dir), "发布前应存在本次导出的临时文件");
    let (orig, _) = desk.export_job(&json!("原任务")).unwrap();
    let orig_before = orig.load(SeqCst);
    let (holding_tx, holding_rx) = std::sync::mpsc::channel();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let desk_b = desk.clone();
    let committer = std::thread::spawn(move || {
        let mut session = desk_b.inner.lock().unwrap();
        let _ = holding_tx.send(());
        let r = session.act("commit", json!({"key":"更新"}), &desk_b);
        let no_warning = r
            .as_ref()
            .map(|v| v.get("agingWarning").is_none())
            .unwrap_or(false);
        let rev = session.revision;
        let _ = done_tx.send((r.map(|_| no_warning).map_err(|e| format!("{e:#}")), rev));
    });
    holding_rx
        .recv_timeout(限时)
        .expect("提交线程须先取得主会话锁");
    let deadline = Instant::now() + 限时;
    loop {
        let hit = desk
            .aging_jobs
            .lock()
            .unwrap()
            .get(key)
            .is_some_and(|t| t.load(SeqCst) >= 1);
        if hit {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "提交未在限时内进入取消等待，疑似持主会话锁时被导出死锁"
        );
        std::thread::yield_now();
    }
    assert!(
        desk.inner.try_lock().is_err(),
        "提交线程须持主会话锁等待导出写盘"
    );
    assert!(
        matches!(
            done_rx.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ),
        "导出仍在写盘时提交须等待 writers 写锁"
    );
    release_tx.send(()).unwrap();
    let (committed, rev) = done_rx
        .recv_timeout(限时)
        .expect("原提交导入不得被账龄导出死锁");
    assert_eq!(committed.unwrap(), true, "提交导入须成功完成且无账龄告警");
    assert_eq!(rev, 2);
    assert_eq!(
        orig.load(SeqCst),
        orig_before + 1,
        "原提交导入取消全部任务的语义保持不变"
    );
    let exported = export_rx
        .recv_timeout(限时)
        .expect("账龄导出须在提交后限时结束");
    match exported {
        Ok(v) => assert_eq!(v, Value::Null, "被提交取消的导出不得报成功：{v}"),
        Err(e) => assert!(e.contains("取消"), "{e}"),
    }
    worker.join().unwrap();
    committer.join().unwrap();
    assert!(!target.exists(), "提交后不得发布旧导出目标");
    assert!(五阶无临时残留(&dir));
    assert!(desk.aging_jobs.lock().unwrap().is_empty());
    // 提交导入在同一事务内清空旧账龄结果，旧编号不可再用，原查账入口正常。
    let st = desk
        .inner
        .lock()
        .unwrap()
        .act("aging", json!({"view":"status"}), &desk)
        .unwrap();
    assert_eq!(st["state"], "not_calculated", "{st}");
    assert_eq!(st["resultId"], Value::Null, "{st}");
    let info = desk
        .inner
        .lock()
        .unwrap()
        .act("info", json!({}), &desk)
        .unwrap();
    assert!(info.is_object(), "{info}");
    assert_eq!(info["revision"], 2);
}

// 建两条同批待核实候选的合成账：同一单位甲分两笔转给乙、丙（同凭证两行）。
fn 建账两条待核实(tag: &str) -> PathBuf {
    let path = 临时账套(tag);
    let mut c = db::open(&path).unwrap();
    let mut b = Batch::new(
        &c,
        vec![
            账表(
                "余额.csv",
                "科目编码,期初余额,累计借方,累计贷方,期末余额\n1122,0,180,80,100\n6001,0,0,100,-100",
            ),
            账表(
                "序时账.csv",
                "公司,账簿,期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户\n\
                 甲,主,202606,2026-06-01,记,1,1122,应收账款,销售甲,100,,甲\n\
                 甲,主,202606,2026-06-01,记,1,6001,主营业务收入,销售,,100,\n\
                 甲,主,202606,2026-06-15,记,2,1122,应收账款,往来调户 代收,,60,甲\n\
                 甲,主,202606,2026-06-15,记,2,1122,应收账款,往来调户 代收,60,,乙\n\
                 甲,主,202606,2026-06-20,记,3,1122,应收账款,往来调户 代收,,20,甲\n\
                 甲,主,202606,2026-06-20,记,3,1122,应收账款,往来调户 代收,20,,丙",
            ),
        ],
    )
    .unwrap();
    b.cards[0].year = "2026".into();
    b.preview(&mut c).unwrap();
    b.commit(&mut c, "更新").unwrap();
    drop(c);
    path
}

// 五阶待办③：旧 meta 残留（清理失败）时只提示过期需重算，保留人工历史；
// 不冒充 0 待办，有效快照待办按原核对恢复显示且可继续处置。
#[test]
fn 待办对照_残留失效结果提示重算保留历史不冒充零待办() {
    let path = 建账两条待核实("残留待办");
    let mut s = Session {
        path: path.clone(),
        db: Some(db::open(&path).unwrap()),
        ..Default::default()
    };
    let job = Desk::default();
    let _rid = 真实计算(&mut s, &job);
    let rv = s.act("aging", json!({"view":"reviews"}), &job).unwrap();
    assert_eq!(rv["pendingCount"], json!(2), "{rv}");
    let ids: Vec<String> = rv["pending"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap().to_owned())
        .collect();
    let (p1, p2) = (ids[0].clone(), ids[1].clone());
    s.act(
        "agingReview",
        json!({"id":p1,"decision":"承接原款","basis":"已核实承接","cutoffDate":"2026-12-31"}),
        &job,
    )
    .unwrap();
    let rv = s.act("aging", json!({"view":"reviews"}), &job).unwrap();
    assert_eq!(rv["pendingCount"], json!(1), "{rv}");
    assert_eq!(rv["pending"][0]["id"], json!(p2));
    assert_eq!(rv["pending"][0]["rowCount"], json!(2));
    let snap_n = |s: &Session| -> i64 {
        s.db.as_ref()
            .unwrap()
            .query_row("SELECT count(*) FROM aging_input WHERE kind='pending'", [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(snap_n(&s), 1, "首个判断后应保存同批待办快照");
    // 重新计算：产生新结果，同时清掉旧批次快照，不再沿用旧批次。
    let calc = s.act("agingCalculate", json!({}), &job).unwrap();
    assert_eq!(calc["saved"], true, "{calc}");
    assert_eq!(snap_n(&s), 0, "重新计算须清掉旧批次快照，不能复用");
    let rv = s.act("aging", json!({"view":"reviews"}), &job).unwrap();
    assert_eq!(rv["pendingCount"], json!(1), "{rv}");
    assert_eq!(rv["staleResult"], json!(false), "{rv}");
    let p2 = rv["pending"][0]["id"].as_str().unwrap().to_owned();
    // 模拟清理失败：旧 meta 残留。
    s.db
        .as_ref()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail_residual_delete BEFORE DELETE ON analysis_results
             WHEN old.kind='账龄' BEGIN SELECT RAISE(ABORT,'模拟清理失败'); END;",
        )
        .unwrap();
    let summary = s
        .act("config", json!({"key":"1122","rule":"客户"}), &job)
        .unwrap();
    assert!(summary["agingWarning"].as_str().is_some(), "{summary}");
    assert!(
        s.act("aging", json!({"view":"status"}), &job).is_err(),
        "残留旧余额必须拒读"
    );
    let rv = s
        .act("aging", json!({"view":"reviews"}), &job)
        .expect("残留时核实记录页仍须返回明确失效提示");
    assert_eq!(rv["staleResult"], json!(true), "残留旧 meta 必须明示过期需重算：{rv}");
    let msg = rv["staleMessage"].as_str().unwrap_or("");
    assert!(
        msg.contains("已失效") && msg.contains("重新计算"),
        "失效提示须说明旧结果已失效并需重新计算：{rv}"
    );
    let records = rv["records"].as_array().unwrap();
    assert_eq!(records.len(), 1, "残留时人工核实历史须保留：{rv}");
    assert_eq!(records[0]["id"], json!(p1));
    assert!(rv["pending"].as_array().unwrap().is_empty(), "{rv}");
    // 残留期间不得把失效结果当成可提交候选；提交须明确提示先重算。
    let err = s
        .act(
            "agingReview",
            json!({"id":p2,"decision":"退回待核实","basis":"残留期提交","cutoffDate":"2026-12-31"}),
            &job,
        )
        .unwrap_err()
        .to_string();
    assert!(err.contains("重新计算"), "残留期间提交须提示重新计算：{err}");
    assert_eq!(snap_n(&s), 0);
    // 解除故障后重新计算：状态恢复，人工历史保留，新结果可继续核实。
    s.db
        .as_ref()
        .unwrap()
        .execute_batch("DROP TRIGGER fail_residual_delete")
        .unwrap();
    let calc = s.act("agingCalculate", json!({}), &job).unwrap();
    assert_eq!(calc["saved"], json!(true), "{calc}");
    let rv = s.act("aging", json!({"view":"reviews"}), &job).unwrap();
    assert_eq!(rv["staleResult"], json!(false), "{rv}");
    assert_eq!(rv["pendingCount"], json!(1), "{rv}");
    assert_eq!(rv["records"].as_array().unwrap().len(), 1, "{rv}");
    let p2 = rv["pending"][0]["id"].as_str().unwrap().to_owned();
    let saved = s
        .act(
            "agingReview",
            json!({"id":p2,"decision":"退回待核实","basis":"退回补证","cutoffDate":"2026-12-31"}),
            &job,
        )
        .unwrap();
    assert_eq!(saved["saved"], json!(true), "{saved}");
    let rv = s.act("aging", json!({"view":"reviews"}), &job).unwrap();
    assert_eq!(rv["records"].as_array().unwrap().len(), 2, "{rv}");
}

// 五阶试算另存：读取真实工作簿参数说明与首个结果页合计，核对导出与试算摘要一致。
fn 五阶参数项(path: &Path) -> std::collections::BTreeMap<String, String> {
    use calamine::{open_workbook_auto, Data, Reader};
    let mut wb = open_workbook_auto(path).expect("读取工作簿");
    let q = wb.worksheet_range("参数说明").expect("参数说明页");
    let mut out = std::collections::BTreeMap::new();
    for (i, row) in q.rows().enumerate() {
        if i == 0 {
            continue;
        }
        let Some(k) = row.first() else { continue };
        let key = match k {
            Data::String(s) => s.trim().to_owned(),
            Data::Empty => continue,
            other => other.to_string().trim().to_owned(),
        };
        if key.is_empty() {
            continue;
        }
        let val = match row.get(1) {
            Some(Data::String(s)) => s.trim().to_owned(),
            Some(Data::Empty) | None => String::new(),
            Some(other) => other.to_string().trim().to_owned(),
        };
        out.entry(key).or_insert(val);
    }
    out
}

fn 五阶首结果合计(path: &Path) -> i64 {
    use calamine::{open_workbook_auto, Data, Reader};
    let mut wb = open_workbook_auto(path).expect("读取工作簿");
    let q = wb.worksheet_range("账龄计算结果").expect("账龄计算结果页");
    let mut rows = q.rows();
    let header = rows.next().expect("结果页表头");
    let texts: Vec<String> = header
        .iter()
        .map(|d| match d {
            Data::String(s) => s.trim().to_owned(),
            other => other.to_string().trim().to_owned(),
        })
        .collect();
    let ci = texts.iter().position(|h| h == "期末余额").expect("期末余额列");
    for row in rows {
        let first = row
            .first()
            .map(|d| match d {
                Data::String(s) => s.trim().to_owned(),
                other => other.to_string().trim().to_owned(),
            })
            .unwrap_or_default();
        if !first.contains("合计") {
            continue;
        }
        return match row.get(ci) {
            Some(Data::Float(f)) => (f * 10000.0).round() as i64,
            Some(Data::String(s)) => crate::aging::money::parse(s.trim()).unwrap(),
            Some(Data::Int(i)) => (*i) * 10000,
            other => panic!("合计金额无法读取：{other:?}"),
        };
    }
    panic!("未找到合计行：{}", path.display());
}

// 五阶试算另存：真实试算可直接导出且省略 resultId；显式编号必须严格一致；
// 内联、跨请求、跨账、伪造或无试算一律拒绝，已保存导出仍强制当前有效编号。
#[test]
fn 五阶_试算直接导出省略编号与严格编号校验() {
    let dir = 五阶唯一目录("试算另存");
    let path = 五阶唯一目录("试算另存账套").join("账套.auditbook");
    五阶导入(&path, 五阶真实余额, 五阶真实序时);
    let mut s = Session {
        path: path.clone(),
        db: Some(db::open(&path).unwrap()),
        ..Default::default()
    };
    let job = Desk::default();
    let rid_saved = 真实计算(&mut s, &job);
    drop(s);
    let before = std::fs::read(&path).unwrap();

    let mut session = cli::open_session(&path).unwrap();
    let desk = Desk::default();
    let mut state = cli::StepState::default();
    let step = |s: &mut Session, st: &mut cli::StepState, v: Value| {
        cli::run_one_step(s, st, &desk, &v)
    };

    // 已保存导出：缺编号、null/空白/带首尾空白/错编号均拒绝且不生成文件。
    for (i, (a, needle)) in [
        (json!({"cutoffDate":"2026-12-31"}), "须指定结果编号 resultId"),
        (json!({"resultId":null,"cutoffDate":"2026-12-31"}), "非空字符串"),
        (json!({"resultId":"","cutoffDate":"2026-12-31"}), "非空字符串"),
        (json!({"resultId":"   ","cutoffDate":"2026-12-31"}), "非空字符串"),
        (
            json!({"resultId":format!(" {rid_saved}"),"cutoffDate":"2026-12-31"}),
            "首尾空白",
        ),
        (json!({"resultId":"错误编号","cutoffDate":"2026-12-31"}), "不符或已失效"),
    ]
    .into_iter()
    .enumerate()
    {
        let p = dir.join(format!("已保存拒绝{i}.xlsx"));
        let r = step(
            &mut session,
            &mut state,
            json!({"op":"export","a":{"path":p,"aging":a}}),
        );
        assert_eq!(r["ok"], false, "{r}");
        let err = r["error"].as_str().unwrap_or("");
        assert!(err.contains(needle), "已保存导出拒绝原因应含“{needle}”：{r}");
        assert!(!p.exists(), "拒绝不得生成文件");
    }
    let saved_xlsx = dir.join("已保存导出.xlsx");
    let r = step(
        &mut session,
        &mut state,
        json!({"op":"export","a":{
            "path":saved_xlsx,
            "aging":{"resultId":rid_saved,"cutoffDate":"2026-12-31"}
        }}),
    );
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["data"]["trial"], json!(false));
    crate::aging::excel::verify_workbook_bytes(&std::fs::read(&saved_xlsx).unwrap()).unwrap();

    // 无同请求试算：显式 trial/source 即使省略编号也拒绝；内联对象拒绝。
    for (i, a) in [
        json!({"trial":true}),
        json!({"source":"trial"}),
        json!({"trial":true,"resultId":rid_saved}),
    ]
    .into_iter()
    .enumerate()
    {
        let p = dir.join(format!("无试算{i}.xlsx"));
        let r = step(
            &mut session,
            &mut state,
            json!({"op":"export","a":{"path":p,"aging":a}}),
        );
        assert_eq!(r["ok"], false, "{r}");
        assert!(
            r["error"].as_str().unwrap_or("").contains("没有临时试算结果"),
            "{r}"
        );
        assert!(!p.exists());
    }
    let inline = dir.join("内联.xlsx");
    let r = step(
        &mut session,
        &mut state,
        json!({"op":"export","a":{
            "path":inline,
            "aging":{"trial":{"resultId":"伪造"}}
        }}),
    );
    assert_eq!(r["ok"], false, "{r}");
    assert!(r["error"].as_str().unwrap_or("").contains("内联"), "{r}");
    assert!(!inline.exists());

    // 单日真实试算：直接导出省略 resultId，工作簿补本次真实编号、日期、金额。
    let tr = step(
        &mut session,
        &mut state,
        json!({"op":"agingTrial","a":{
            "startDate":"2026-01-01","cutoffDate":"2026-12-31",
            "limitsDays":[180,365,730],"includeBills":false
        }}),
    );
    assert_eq!(tr["ok"], true, "{tr}");
    assert_eq!(tr["data"]["trial"], json!(true));
    let tid = tr["data"]["resultId"].as_str().unwrap().to_owned();
    let parties = step(
        &mut session,
        &mut state,
        json!({"op":"aging","a":{
            "source":"trial","view":"parties","cutoffDate":"2026-12-31"
        }}),
    );
    assert_eq!(parties["ok"], true, "{parties}");
    let closing = parties["data"]["totals"]["closing"].as_str().unwrap().to_owned();
    let single_xlsx = dir.join("单日试算直接导出.xlsx");
    let ex = step(
        &mut session,
        &mut state,
        json!({"op":"export","a":{"path":single_xlsx,"aging":{"trial":true}}}),
    );
    assert_eq!(ex["ok"], true, "{ex}");
    assert_eq!(ex["data"]["trial"], json!(true));
    crate::aging::excel::verify_workbook_bytes(&std::fs::read(&single_xlsx).unwrap()).unwrap();
    let params = 五阶参数项(&single_xlsx);
    assert_eq!(params.get("结果编号").map(String::as_str), Some(tid.as_str()));
    assert_eq!(params.get("起算日").map(String::as_str), Some("2026-01-01"));
    assert_eq!(params.get("截止日").map(String::as_str), Some("2026-12-31"));
    assert!(params.get("试算标记").is_some_and(|s| s.starts_with("是")));
    assert_eq!(params.get("预览标记").map(String::as_str), Some("否"));
    assert_eq!(
        五阶首结果合计(&single_xlsx),
        crate::aging::money::parse(&closing).unwrap(),
        "试算导出金额应与同请求试算分户合计一致"
    );

    // 显式同编号（source=trial）与顶层 trial 字段两种写法均可导出。
    let explicit_xlsx = dir.join("单日试算显式编号导出.xlsx");
    let ex2 = step(
        &mut session,
        &mut state,
        json!({"op":"export","a":{
            "path":explicit_xlsx,
            "aging":{"source":"trial","resultId":tid,"cutoffDate":"2026-12-31"}
        }}),
    );
    assert_eq!(ex2["ok"], true, "{ex2}");
    crate::aging::excel::verify_workbook_bytes(&std::fs::read(&explicit_xlsx).unwrap()).unwrap();
    let top_xlsx = dir.join("单日试算顶层字段导出.xlsx");
    let ex_top = step(
        &mut session,
        &mut state,
        json!({"op":"export","a":{
            "path":top_xlsx,"aging":true,"trial":true
        }}),
    );
    assert_eq!(ex_top["ok"], true, "{ex_top}");
    assert_eq!(五阶参数项(&top_xlsx).get("结果编号").map(String::as_str), Some(tid.as_str()));

    // 显式编号严格校验：错号、空白、带首尾空白均拒绝，不生成文件。
    for (i, (rid, needle)) in [
        ("不是本次返回编号".to_string(), "试算结果编号不符"),
        ("".to_string(), "非空字符串"),
        ("   ".to_string(), "非空字符串"),
        (format!(" {tid}"), "首尾空白"),
        (format!("{tid} "), "首尾空白"),
    ]
    .into_iter()
    .enumerate()
    {
        let p = dir.join(format!("试算错号拒绝{i}.xlsx"));
        let r = step(
            &mut session,
            &mut state,
            json!({"op":"export","a":{
                "path":p,"aging":{"trial":true,"resultId":rid}
            }}),
        );
        assert_eq!(r["ok"], false, "{r}");
        assert!(
            r["error"].as_str().unwrap_or("").contains(needle),
            "试算编号拒绝原因应含“{needle}”：{r}"
        );
        assert!(!p.exists());
    }

    // 多日试算：省略编号直接导出全部截止日，首张参数说明与摘要同日同号。
    let tr2 = step(
        &mut session,
        &mut state,
        json!({"op":"agingTrial","a":{
            "startDate":"2026-01-01","cutoffDates":["2026-06-30","2026-12-31"],
            "limitsDays":[180,365,730],"includeBills":false
        }}),
    );
    assert_eq!(tr2["ok"], true, "{tr2}");
    let tid2 = tr2["data"]["resultId"].as_str().unwrap().to_owned();
    let p0630 = step(
        &mut session,
        &mut state,
        json!({"op":"aging","a":{
            "source":"trial","view":"parties","cutoffDate":"2026-06-30"
        }}),
    );
    assert_eq!(p0630["ok"], true, "{p0630}");
    let close0630 = p0630["data"]["totals"]["closing"].as_str().unwrap().to_owned();
    let multi_xlsx = dir.join("多日试算直接导出.xlsx");
    let ex3 = step(
        &mut session,
        &mut state,
        json!({"op":"export","a":{"path":multi_xlsx,"aging":{"source":"trial"}}}),
    );
    assert_eq!(ex3["ok"], true, "{ex3}");
    crate::aging::excel::verify_workbook_bytes(&std::fs::read(&multi_xlsx).unwrap()).unwrap();
    let mp = 五阶参数项(&multi_xlsx);
    assert_eq!(mp.get("结果编号").map(String::as_str), Some(tid2.as_str()));
    assert_eq!(mp.get("起算日").map(String::as_str), Some("2026-01-01"));
    assert_eq!(mp.get("截止日").map(String::as_str), Some("2026-06-30"));
    assert!(mp.get("试算标记").is_some_and(|s| s.starts_with("是")));
    assert_eq!(mp.get("预览标记").map(String::as_str), Some("否"));
    assert_eq!(
        五阶首结果合计(&multi_xlsx),
        crate::aging::money::parse(&close0630).unwrap()
    );
    {
        use calamine::{open_workbook_auto, Reader};
        let wb = open_workbook_auto(&multi_xlsx).unwrap();
        assert!(
            wb.sheet_names().iter().any(|n| n == "账龄计算结果(2026-12-31)"),
            "多日试算直接导出应含第二截止日结果页：{:?}",
            wb.sheet_names()
        );
    }

    // 跨请求/跨账新步骤状态不能消费上一请求的试算（显式旧号亦拒绝）。
    let mut fresh_state = cli::StepState::default();
    for (i, a) in [
        json!({"trial":true}),
        json!({"trial":true,"resultId":tid}),
        json!({"source":"trial","resultId":tid}),
    ]
    .into_iter()
    .enumerate()
    {
        let p = dir.join(format!("跨请求试算{i}.xlsx"));
        let r = step(
            &mut session,
            &mut fresh_state,
            json!({"op":"export","a":{"path":p,"aging":a}}),
        );
        assert_eq!(r["ok"], false, "{r}");
        assert!(
            r["error"].as_str().unwrap_or("").contains("没有临时试算结果"),
            "{r}"
        );
        assert!(!p.exists());
    }
    drop(session);

    // 核查预览真实试算：preview 与 trial 标记同时保留，直接导出省略编号。
    let pv_path = dir.join("预览账套.auditbook");
    五阶导入(&pv_path, 五阶待核实余额, 五阶待核实序时);
    let pv_before = std::fs::read(&pv_path).unwrap();
    let mut pvs = cli::open_session(&pv_path).unwrap();
    let mut pvst = cli::StepState::default();
    let trp = step(
        &mut pvs,
        &mut pvst,
        json!({"op":"agingTrial","a":{
            "startDate":"2026-01-01","cutoffDate":"2026-12-31",
            "limitsDays":[365,1095],"includeBills":false
        }}),
    );
    assert_eq!(trp["ok"], true, "{trp}");
    assert_eq!(trp["data"]["preview"], json!(true), "{trp}");
    let ptid = trp["data"]["resultId"].as_str().unwrap().to_owned();
    let prev_xlsx = dir.join("核查预览试算直接导出.xlsx");
    let exp = step(
        &mut pvs,
        &mut pvst,
        json!({"op":"export","a":{"path":prev_xlsx,"aging":{"trial":true}}}),
    );
    assert_eq!(exp["ok"], true, "{exp}");
    assert_eq!(exp["data"]["trial"], json!(true));
    crate::aging::excel::verify_workbook_bytes(&std::fs::read(&prev_xlsx).unwrap()).unwrap();
    let pp = 五阶参数项(&prev_xlsx);
    assert_eq!(pp.get("结果编号").map(String::as_str), Some(ptid.as_str()));
    assert!(pp.get("试算标记").is_some_and(|s| s.starts_with("是")));
    assert!(pp.get("预览标记").is_some_and(|s| s.starts_with("是")));
    let nature = pp.get("导出性质").map(String::as_str).unwrap_or("");
    assert!(nature.contains("临时试算") && nature.contains("预览稿"), "{nature}");
    drop(pvs);
    assert_eq!(pv_before, std::fs::read(&pv_path).unwrap(), "试算与直接导出不得改写账套");
    assert_eq!(before, std::fs::read(&path).unwrap(), "已保存导出与试算导出不得改写账套");
    五阶无旁日志(&path);
    五阶无旁日志(&pv_path);
}

// 五阶技能核查第 3 项：已保存 opening 是独立期初设置预览，不挂当前结果编号；
// 显式编号/日期必须严格核对；桌面按期初新条件预览不计算、不写回。
#[test]
fn 五阶_opening期初预览不挂结果编号与桌面新条件预览() {
    let path = 建账导入应收("五阶期初分离");
    let job = Desk::default();
    let mut s = Session {
        path: path.clone(),
        db: Some(db::open(&path).unwrap()),
        ..Default::default()
    };
    s.act(
        "agingSettings",
        json!({"startDate":"2026-01-01","cutoffDate":"2026-12-31",
            "limitsDays":[365,1095],"includeBills":false}),
        &job,
    )
    .unwrap();
    let calc = s.act("agingCalculate", json!({}), &job).unwrap();
    assert_eq!(calc["saved"], json!(true), "{calc}");
    let rid = calc["resultId"].as_str().unwrap().to_owned();
    drop(s);
    let before = std::fs::read(&path).unwrap();

    let mut session = cli::open_session(&path).unwrap();
    let desk = Desk::default();
    let mut st = cli::StepState::default();
    let step = |s: &mut Session, st: &mut cli::StepState, v: Value| {
        cli::run_one_step(s, st, &desk, &v)
    };

    // 默认已保存 opening：独立预览，不带当前结果编号。
    let op = step(&mut session, &mut st, json!({"op":"aging","a":{"view":"opening"}}));
    assert_eq!(op["ok"], true, "{op}");
    assert_eq!(op["data"]["view"], "opening");
    assert_eq!(op["data"]["startDate"], "2026-01-01");
    assert_eq!(op["data"]["limitsDays"], json!([365, 1095]));
    assert!(
        op["data"].get("resultId").is_none_or(Value::is_null),
        "未指定编号的已保存 opening 不得回填当前结果编号：{op}"
    );
    assert!(op["data"].get("trial").is_none_or(Value::is_null), "{op}");

    // 新起算日期初预览：成功且不挂 R1 编号，不写账套不触发计算。
    let op_new = step(
        &mut session,
        &mut st,
        json!({"op":"aging","a":{"view":"opening","startDate":"2026-02-01"}}),
    );
    assert_eq!(op_new["ok"], true, "{op_new}");
    assert_eq!(op_new["data"]["startDate"], "2026-02-01");
    assert!(
        op_new["data"].get("resultId").is_none_or(Value::is_null),
        "不同起算日的期初预览不得挂已存结果编号：{op_new}"
    );
    assert!(op_new["data"]["rows"].as_array().is_some(), "{op_new}");

    // 显式 R1 配不同起算日属错误请求，不得默默替换或混用。
    let bad_mix = step(
        &mut session,
        &mut st,
        json!({"op":"aging","a":{
            "view":"opening","startDate":"2026-02-01","resultId":rid
        }}),
    );
    assert_eq!(bad_mix["ok"], false, "{bad_mix}");
    let e = bad_mix["error"].as_str().unwrap_or("");
    assert!(e.contains("起算日") && e.contains("不符"), "{bad_mix}");

    // 空白/带首尾空白/错误编号 opening 均拒绝。
    for (i, (rid_bad, needle)) in [
        ("".to_string(), "不能为空"),
        ("   ".to_string(), "不能为空"),
        (format!(" {rid}"), "首尾空白"),
        ("错误编号".to_string(), "不符或已失效"),
    ]
    .into_iter()
    .enumerate()
    {
        let r = step(
            &mut session,
            &mut st,
            json!({"op":"aging","a":{"view":"opening","resultId":rid_bad}}),
        );
        assert_eq!(r["ok"], false, "case{i} {r}");
        assert!(
            r["error"].as_str().unwrap_or("").contains(needle),
            "case{i} 应含“{needle}”：{r}"
        );
    }

    // 截止日：opening 不接受未计算截止日；与当前结果一致时允许。
    let bad_cut = step(
        &mut session,
        &mut st,
        json!({"op":"aging","a":{"view":"opening","cutoffDate":"2026-06-30"}}),
    );
    assert_eq!(bad_cut["ok"], false, "{bad_cut}");
    assert!(bad_cut["error"].as_str().unwrap_or("").contains("未计算截止日"), "{bad_cut}");
    let good_cut = step(
        &mut session,
        &mut st,
        json!({"op":"aging","a":{"view":"opening","cutoffDate":"2026-12-31"}}),
    );
    assert_eq!(good_cut["ok"], true, "{good_cut}");
    assert!(good_cut["data"].get("resultId").is_none_or(Value::is_null), "{good_cut}");

    // 显式同编号且起算日一致：保留用户显式指定的当前编号。
    let op_rid = step(
        &mut session,
        &mut st,
        json!({"op":"aging","a":{"view":"opening","resultId":rid}}),
    );
    assert_eq!(op_rid["ok"], true, "{op_rid}");
    assert_eq!(op_rid["data"]["resultId"], rid.as_str());
    assert_eq!(op_rid["data"]["startDate"], "2026-01-01");

    // 读已保存结果视图错起算日严格拒绝，不默默替换。
    for (i, a) in [
        json!({"view":"parties","resultId":rid,"cutoffDate":"2026-12-31","startDate":"2026-02-01"}),
        json!({"view":"sources","resultId":rid,"cutoffDate":"2026-12-31",
               "startDate":"2026-02-01","code":"1122","party":"甲"}),
        json!({"view":"reconcile","resultId":rid,"cutoffDate":"2026-12-31","startDate":"2026-02-01"}),
        json!({"view":"subjects","resultId":rid,"cutoffDate":"2026-12-31","startDate":"2026-02-01"}),
    ]
    .into_iter()
    .enumerate()
    {
        let r = step(&mut session, &mut st, json!({"op":"aging","a":a}));
        assert_eq!(r["ok"], false, "读结果错起算日 case{i} {r}");
        let e = r["error"].as_str().unwrap_or("");
        assert!(e.contains("起算日") && e.contains("不符"), "case{i} {r}");
    }
    // 已保存结果视图缺编号/缺截止日仍拒绝。
    let miss_rid = step(
        &mut session,
        &mut st,
        json!({"op":"aging","a":{"view":"parties","cutoffDate":"2026-12-31"}}),
    );
    assert_eq!(miss_rid["ok"], false, "{miss_rid}");
    assert!(miss_rid["error"].as_str().unwrap_or("").contains("须指定结果编号"), "{miss_rid}");
    drop(session);
    assert_eq!(before, std::fs::read(&path).unwrap(), "期初预览与查询不得改写账套文件");

    // 原桌面期初预览：按新起算日预览且不计算、不改变当前结果。
    let mut s2 = Session {
        path: path.clone(),
        db: Some(db::open(&path).unwrap()),
        ..Default::default()
    };
    let header_before = crate::aging::store::read_header(s2.db.as_ref().unwrap())
        .unwrap()
        .expect("应有已保存结果")
        .id;
    let d_op = s2
        .act("aging", json!({"view":"opening","startDate":"2026-07-01"}), &job)
        .unwrap();
    assert_eq!(d_op["view"], "opening", "{d_op}");
    assert_eq!(d_op["startDate"], "2026-07-01", "{d_op}");
    assert!(d_op.get("resultId").is_none(), "桌面 opening 不带结果编号：{d_op}");
    assert!(d_op["rows"].as_array().is_some_and(|r| !r.is_empty()), "{d_op}");
    let header_after = crate::aging::store::read_header(s2.db.as_ref().unwrap())
        .unwrap()
        .expect("计算结果应保留")
        .id;
    assert_eq!(header_before, header_after, "期初预览不得顺带重算或换结果");
    let st_after = s2.act("aging", json!({"view":"status"}), &job).unwrap();
    assert_eq!(st_after["state"], "ready", "{st_after}");
    assert_eq!(st_after["resultId"], rid.as_str());
    assert_eq!(st_after["startDate"], "2026-01-01", "状态中的真实结果起算日不得被预览改掉");
    drop(s2);

    // 没有结果时：独立期初设置预览可用，仍不计算不建结果。
    let p2 = 建账导入应收("五阶未算期初");
    let mut s3 = Session {
        path: p2.clone(),
        db: Some(db::open(&p2).unwrap()),
        ..Default::default()
    };
    s3.act(
        "agingSettings",
        json!({"startDate":"2026-01-01","cutoffDate":"2026-12-31",
            "limitsDays":[365,1095],"includeBills":false}),
        &job,
    )
    .unwrap();
    let d3 = s3
        .act("aging", json!({"view":"opening","startDate":"2026-02-01"}), &job)
        .unwrap();
    assert_eq!(d3["startDate"], "2026-02-01", "{d3}");
    assert!(d3["rows"].as_array().is_some(), "{d3}");
    assert!(d3.get("resultId").is_none(), "{d3}");
    let st3 = s3.act("aging", json!({"view":"status"}), &job).unwrap();
    assert_eq!(st3["state"], "not_calculated", "期初预览不得顺带计算：{st3}");
    assert!(
        crate::aging::store::read_header(s3.db.as_ref().unwrap()).unwrap().is_none(),
        "期初预览不得写入账龄结果"
    );
    drop(s3);
    let before2 = std::fs::read(&p2).unwrap();
    let mut cs3 = cli::open_session(&p2).unwrap();
    let mut st3c = cli::StepState::default();
    let c3 = step(
        &mut cs3,
        &mut st3c,
        json!({"op":"aging","a":{"view":"opening","startDate":"2026-02-01"}}),
    );
    assert_eq!(c3["ok"], true, "{c3}");
    assert_eq!(c3["data"]["startDate"], "2026-02-01", "{c3}");
    assert!(c3["data"].get("resultId").is_none_or(Value::is_null), "无结果时不得填空/假编号：{c3}");
    let s3c = step(&mut cs3, &mut st3c, json!({"op":"aging","a":{"view":"status"}}));
    assert_eq!(s3c["data"]["state"], "not_calculated", "{s3c}");
    drop(cs3);
    assert_eq!(before2, std::fs::read(&p2).unwrap(), "未计算账套期初预览不得写账");
    五阶无旁日志(&path);
    五阶无旁日志(&p2);
}

// 五阶技能核查第 1 项：开口期初档与精确天数共存的来源明细固定为展示文本列型，
// 保留行级 days/daysText 与精确筛选；另存真实合成账供 Skill 复测。
#[test]
fn 五阶_开口期初档来源文本列型与导出() {
    let fixture_out = std::env::var_os("WUJIE_OPENING_FIXTURE").map(PathBuf::from);
    let path = match &fixture_out {
        Some(p) => {
            if let Some(parent) = p.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            assert!(!p.exists(), "开口期初夹具应为新路径：{}", p.display());
            p.clone()
        }
        None => 五阶唯一目录("开口期初").join("账套_08_开口期初档_已保存.auditbook"),
    };
    {
        let mut c = db::open(&path).unwrap();
        let mut b = Batch::new(
            &c,
            vec![
                账表(
                    "科目余额表.csv",
                    "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n\
                     202601,1122,应收账款,100,20,,120",
                ),
                账表(
                    "辅助余额.csv",
                    "期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额\n\
                     202601,1122,应收账款,客户甲,100,,,100",
                ),
                账表(
                    "序时账.csv",
                    "期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户\n\
                     202601,2026-01-10,记,1,1122,应收账款,赊销,20,,客户甲\n\
                     202601,2026-01-10,记,1,6001,主营业务收入,销售,,20,",
                ),
            ],
        )
        .unwrap();
        b.preview(&mut c).unwrap();
        b.commit(&mut c, "更新").unwrap();
    }
    let job = Desk::default();
    let mut s = Session {
        path: path.clone(),
        db: Some(db::open(&path).unwrap()),
        ..Default::default()
    };
    let saved = s
        .act(
            "agingSettings",
            json!({"startDate":"2026-01-01","cutoffDate":"2026-01-31",
                "limitsDays":[30,60],"includeBills":false,
                "opening":[{
                    "code":"1122","party":"客户甲","dir":"借","balance":"100.0000",
                    "bands":["0.0000","0.0000","100.0000"],
                    "source":"手工","explicit":true,"touched":true
                }]}),
            &job,
        )
        .unwrap();
    assert_eq!(saved["saved"], json!(true), "{saved}");
    let calc = s.act("agingCalculate", json!({}), &job).unwrap();
    assert_eq!(calc["saved"], json!(true), "{calc}");
    let rid = calc["resultId"].as_str().unwrap().to_owned();
    let src = s
        .act(
            "aging",
            json!({"view":"sources","resultId":rid,"cutoffDate":"2026-01-31",
                "code":"1122","party":"客户甲"}),
            &job,
        )
        .unwrap();
    assert_eq!(src["colTypes"]["days"], json!("text"), "{src}");
    assert_eq!(src["colTypes"]["amount"], json!("amount"));
    assert_eq!(src["colTypes"]["from"], json!("date"));
    assert_eq!(src["colTypes"]["code"], json!("code"));
    assert_eq!(src["total"], json!(2), "{src}");
    let rows = src["rows"].as_array().unwrap();
    let open_row = rows
        .iter()
        .find(|r| r["daysText"].as_str().is_some_and(|s| s.ends_with("天以上")))
        .expect("应有开口期初档行");
    assert_eq!(open_row["days"], json!("91天以上"));
    assert_eq!(open_row["daysText"], json!("91天以上"));
    assert_eq!(open_row["cells"][7], json!("91天以上"));
    let exact_row = rows.iter().find(|r| r["daysText"] == json!("21")).expect("应有精确天数行");
    assert_eq!(exact_row["days"], json!(21));
    assert_eq!(exact_row["daysText"], json!("21"));
    assert_eq!(exact_row["cells"][7], json!("21"));
    // 精确筛选、分页与其他表列型不受影响。
    let filtered = s
        .act(
            "aging",
            json!({"view":"sources","resultId":rid,"cutoffDate":"2026-01-31",
                "code":"1122","party":"客户甲","olderThanDays":30}),
            &job,
        )
        .unwrap();
    assert_eq!(filtered["total"], json!(1), "{filtered}");
    assert_eq!(filtered["rows"][0]["daysText"], json!("91天以上"));
    let page = s
        .act(
            "aging",
            json!({"view":"sources","resultId":rid,"cutoffDate":"2026-01-31",
                "code":"1122","party":"客户甲","full":true}),
            &job,
        )
        .unwrap();
    assert_eq!(page["rows"].as_array().unwrap().len(), 2);
    let parties = s
        .act(
            "aging",
            json!({"view":"parties","resultId":rid,"cutoffDate":"2026-01-31"}),
            &job,
        )
        .unwrap();
    assert_eq!(parties["colTypes"]["closing"], json!("amount"));
    assert_eq!(parties["colTypes"]["band0"], json!("amount"));
    assert_eq!(parties["colTypes"]["band2"], json!("amount"));
    assert_eq!(parties["colTypes"]["unit"], json!("text"));
    drop(s);

    let before = std::fs::read(&path).unwrap();
    let dir = 五阶唯一目录("开口期初导出");
    let xlsx = dir.join("开口期初已保存导出.xlsx");
    let mut cs = cli::open_session(&path).unwrap();
    let mut st = cli::StepState::default();
    let desk = Desk::default();
    let step = |s: &mut Session, st: &mut cli::StepState, v: Value| {
        cli::run_one_step(s, st, &desk, &v)
    };
    let ex = step(
        &mut cs,
        &mut st,
        json!({"op":"export","a":{
            "path":xlsx,"aging":{"resultId":rid,"cutoffDate":"2026-01-31"}
        }}),
    );
    assert_eq!(ex["ok"], true, "{ex}");
    crate::aging::excel::verify_workbook_bytes(&std::fs::read(&xlsx).unwrap()).unwrap();
    let cli_src = step(
        &mut cs,
        &mut st,
        json!({"op":"aging","a":{
            "view":"sources","resultId":rid,"cutoffDate":"2026-01-31",
            "code":"1122","party":"客户甲"
        }}),
    );
    assert_eq!(cli_src["ok"], true, "{cli_src}");
    assert_eq!(cli_src["data"]["colTypes"]["days"], json!("text"));
    assert_eq!(cli_src["data"]["rows"], src["rows"]);
    // 开口档来源的试算直接导出（省略 resultId）。
    let tr = step(
        &mut cs,
        &mut st,
        json!({"op":"agingTrial","a":{
            "startDate":"2026-01-01","cutoffDate":"2026-01-31",
            "limitsDays":[30,60],"includeBills":false
        }}),
    );
    assert_eq!(tr["ok"], true, "{tr}");
    let tid = tr["data"]["resultId"].as_str().unwrap().to_owned();
    let txlsx = dir.join("开口期初试算直接导出.xlsx");
    let tex = step(
        &mut cs,
        &mut st,
        json!({"op":"export","a":{"path":txlsx,"aging":{"trial":true}}}),
    );
    assert_eq!(tex["ok"], true, "{tex}");
    crate::aging::excel::verify_workbook_bytes(&std::fs::read(&txlsx).unwrap()).unwrap();
    assert_eq!(
        五阶参数项(&txlsx).get("结果编号").map(String::as_str),
        Some(tid.as_str())
    );
    drop(cs);
    assert_eq!(before, std::fs::read(&path).unwrap(), "读取/导出/试算不得改写开口档账套");
    五阶无旁日志(&path);
}

// 入口整改1：清理失败残留/导入变化后旧结果头仍在，CLI 显式旧号 opening 必须按真实有效性拒绝；
// 不带编号的独立 opening 与独立核实记录仍可查看，且核实记录不得挂失效或空编号。
#[test]
fn 入口整改_CLI旧号有效性期初独立与核实编号() {
    let path = 建账含待核实("入口旧号");
    let mut s = Session {
        path: path.clone(),
        db: Some(db::open(&path).unwrap()),
        ..Default::default()
    };
    let job = Desk::default();
    let _rid0 = 真实计算(&mut s, &job);
    let rv = s.act("aging", json!({"view":"reviews"}), &job).unwrap();
    let pid = rv["pending"][0]["id"].as_str().unwrap().to_owned();
    s.act(
        "agingReview",
        json!({"id":pid,"decision":"退回待核实","basis":"入口整改历史判断","cutoffDate":"2026-12-31"}),
        &job,
    )
    .unwrap();
    let rid = s.act("agingCalculate", json!({}), &job).unwrap()["resultId"]
        .as_str()
        .unwrap()
        .to_owned();
    s.db.as_ref().unwrap().execute_batch(
        "CREATE TRIGGER fail_aging_delete_entry BEFORE DELETE ON analysis_results
         WHEN old.kind='账龄' BEGIN SELECT RAISE(ABORT,'模拟清理失败'); END;",
    ).unwrap();
    let summary = s
        .act("config", json!({"key":"1122","rule":"客户"}), &job)
        .unwrap();
    assert!(summary["agingWarning"].as_str().is_some(), "{summary}");
    assert!(
        crate::aging::store::read_header(s.db.as_ref().unwrap()).unwrap().is_some(),
        "模拟清理失败后旧结果头仍在"
    );
    assert!(
        crate::aging::store::current_result(s.db.as_ref().unwrap()).is_err(),
        "旧结果头已失效"
    );
    drop(s);

    let mut cs = cli::open_session(&path).unwrap();
    let desk = Desk::default();
    let mut st = cli::StepState::default();
    let step = |s: &mut Session, st: &mut cli::StepState, v: Value| {
        cli::run_one_step(s, st, &desk, &v)
    };
    let op_bad = step(
        &mut cs,
        &mut st,
        json!({"op":"aging","a":{"view":"opening","resultId":rid}}),
    );
    assert_eq!(op_bad["ok"], false, "旧号期初必须拒绝：{op_bad}");
    assert!(
        op_bad["error"].as_str().unwrap_or("").contains("不符或已失效"),
        "{op_bad}"
    );
    let op_ok = step(
        &mut cs,
        &mut st,
        json!({"op":"aging","a":{"view":"opening","startDate":"2026-01-01"}}),
    );
    assert_eq!(op_ok["ok"], true, "无编号独立期初不得因失效结果失败：{op_ok}");
    assert_eq!(op_ok["data"]["startDate"], "2026-01-01", "{op_ok}");
    assert!(
        op_ok["data"].get("resultId").is_none_or(Value::is_null),
        "独立期初不得挂失效编号：{op_ok}"
    );
    assert!(
        op_ok["data"]["rows"].is_array(),
        "无编号独立期初应返回期初结构：{op_ok}"
    );
    let rv_ok = step(
        &mut cs,
        &mut st,
        json!({"op":"aging","a":{"view":"reviews"}}),
    );
    assert_eq!(rv_ok["ok"], true, "独立核实记录须可查看：{rv_ok}");
    let rv_rows = rv_ok["data"]["rows"].as_array().unwrap();
    assert_eq!(rv_rows.len(), 1, "{rv_ok}");
    assert!(
        rv_rows[0]["cells"]
            .as_array()
            .is_some_and(|cells| cells.iter().any(|v| v == "入口整改历史判断")),
        "历史判断记录须保留可看：{rv_ok}"
    );
    assert!(
        rv_ok["data"].get("resultId").is_none(),
        "失效结果不得挂到核实记录：{rv_ok}"
    );
    assert_eq!(rv_ok["data"]["staleResult"], json!(true), "{rv_ok}");
    let rv_bad = step(
        &mut cs,
        &mut st,
        json!({"op":"aging","a":{"view":"reviews","resultId":rid}}),
    );
    assert_eq!(rv_bad["ok"], false, "{rv_bad}");
    assert!(
        rv_bad["error"].as_str().unwrap_or("").contains("不符或已失效"),
        "{rv_bad}"
    );
    drop(cs);
}

#[test]
fn 入口整改_导入残留旧号期初拒绝() {
    let path = 建账导入应收("入口导入旧号");
    let mut s = Session {
        path: path.clone(),
        db: Some(db::open(&path).unwrap()),
        ..Default::default()
    };
    let job = Desk::default();
    let rid = 真实计算(&mut s, &job);
    let mut c = s.db.take().unwrap();
    c.execute_batch(
        "CREATE TRIGGER fail_import_aging_entry BEFORE DELETE ON analysis_results
         WHEN old.kind='账龄' BEGIN SELECT RAISE(ABORT,'模拟导入清理失败'); END;",
    ).unwrap();
    let body = "公司,账簿,期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户\n\
        甲,主,202606,2026-06-01,记,1,1122,应收账款,销售,100,,甲\n\
        甲,主,202606,2026-06-01,记,1,6001,主营业务收入,销售,,100,";
    let mut batch = Batch::new(&c, vec![账表("序时账2.csv", body)]).unwrap();
    batch.preview(&mut c).unwrap();
    let result = batch.commit(&mut c, "更新").unwrap();
    assert!(result["agingWarning"].as_str().is_some(), "{result}");
    assert!(crate::aging::store::read_header(&c).unwrap().is_some());
    assert!(crate::aging::store::current_result(&c).is_err());
    drop(c);

    let mut cs = cli::open_session(&path).unwrap();
    let desk = Desk::default();
    let mut st = cli::StepState::default();
    let step = |s: &mut Session, st: &mut cli::StepState, v: Value| {
        cli::run_one_step(s, st, &desk, &v)
    };
    let op_bad = step(
        &mut cs,
        &mut st,
        json!({"op":"aging","a":{"view":"opening","resultId":rid}}),
    );
    assert_eq!(op_bad["ok"], false, "{op_bad}");
    assert!(
        op_bad["error"].as_str().unwrap_or("").contains("不符或已失效"),
        "{op_bad}"
    );
    let op_ok = step(
        &mut cs,
        &mut st,
        json!({"op":"aging","a":{"view":"opening","startDate":"2026-01-01"}}),
    );
    assert_eq!(op_ok["ok"], true, "{op_ok}");
    assert!(
        op_ok["data"].get("resultId").is_none_or(Value::is_null),
        "{op_ok}"
    );
    drop(cs);
}

// 入口整改2：试算来源 reviews/opening 必须带真实 calc 的 trial/preview 两布尔标记，
// 按指定段取预览，多期未指定按全体预览；编号与起点来自本次试算。
#[test]
fn 入口整改_CLI试算核实期初两标记() {
    let path = 建账两条待核实("入口试算标记");
    let mut cs = cli::open_session(&path).unwrap();
    let desk = Desk::default();
    let mut st = cli::StepState::default();
    let step = |s: &mut Session, st: &mut cli::StepState, v: Value| {
        cli::run_one_step(s, st, &desk, &v)
    };
    let tr = step(
        &mut cs,
        &mut st,
        json!({"op":"agingTrial","a":{
            "startDate":"2026-01-01","cutoffDates":["2026-06-10","2026-12-31"],
            "limitsDays":[365,1095],"includeBills":false
        }}),
    );
    assert_eq!(tr["ok"], true, "{tr}");
    let tid = tr["data"]["resultId"].as_str().unwrap().to_owned();
    assert!(!tid.is_empty(), "{tr}");
    assert_eq!(tr["data"]["preview"], json!(true), "待核实结果应为预览：{tr}");
    let secs = tr["data"]["sections"].as_array().unwrap();
    let sec_preview = |d: &str| {
        secs.iter()
            .find(|x| x["cutoffDate"] == d)
            .and_then(|x| x["preview"].as_bool())
            .unwrap_or_else(|| panic!("缺少截止日 {d} 的分段预览：{tr}"))
    };
    assert_eq!(sec_preview("2026-06-10"), false, "{tr}");
    assert_eq!(sec_preview("2026-12-31"), true, "{tr}");

    for (view, cutoff, want_preview) in [
        ("opening", None, true),
        ("opening", Some("2026-06-10"), false),
        ("opening", Some("2026-12-31"), true),
        ("reviews", None, true),
        ("reviews", Some("2026-06-10"), false),
        ("reviews", Some("2026-12-31"), true),
    ] {
        let mut a = json!({"source":"trial","view":view,"all":true});
        if let Some(cut) = cutoff {
            a["cutoffDate"] = json!(cut);
        }
        let r = step(&mut cs, &mut st, json!({"op":"aging","a":a}));
        assert_eq!(r["ok"], true, "{view} {cutoff:?} {r}");
        let d = &r["data"];
        assert_eq!(d["trial"], json!(true), "{view} {cutoff:?} 缺试算标记：{r}");
        assert_eq!(d["preview"], json!(want_preview), "{view} {cutoff:?} 预览标记不符：{r}");
        assert_eq!(d["resultId"], tid.as_str(), "{view} {cutoff:?} 编号不符：{r}");
        assert_eq!(d["startDate"], "2026-01-01", "{view} {cutoff:?} 起点不符：{r}");
    }
    let rv = step(
        &mut cs,
        &mut st,
        json!({"op":"aging","a":{"source":"trial","view":"reviews","cutoffDate":"2026-12-31","all":true}}),
    );
    assert_eq!(rv["data"]["pendingCount"], json!(2), "{rv}");
    drop(cs);

    let path2 = 建账导入应收("入口试算无待");
    let mut cs2 = cli::open_session(&path2).unwrap();
    let mut st2 = cli::StepState::default();
    let tr2 = step(
        &mut cs2,
        &mut st2,
        json!({"op":"agingTrial","a":{
            "startDate":"2026-01-01","cutoffDate":"2026-12-31",
            "limitsDays":[365,1095],"includeBills":false
        }}),
    );
    assert_eq!(tr2["ok"], true, "{tr2}");
    assert_eq!(tr2["data"]["preview"], json!(false), "{tr2}");
    let tid2 = tr2["data"]["resultId"].as_str().unwrap().to_owned();
    for view in ["opening", "reviews"] {
        let r = step(
            &mut cs2,
            &mut st2,
            json!({"op":"aging","a":{"source":"trial","view":view,"all":true}}),
        );
        assert_eq!(r["ok"], true, "{view} {r}");
        assert_eq!(r["data"]["trial"], json!(true), "{view} {r}");
        assert_eq!(r["data"]["preview"], json!(false), "{view} {r}");
        assert_eq!(r["data"]["resultId"], tid2.as_str(), "{view} {r}");
        assert_eq!(r["data"]["startDate"], "2026-01-01", "{view} {r}");
    }
    drop(cs2);
}

// 入口整改3：桌面导出请求只对显式非法 resultId/cutoffDate 拒绝，不静默取当前值；
// 合法缺省保留，过期/失效结果头即使存在也拒绝。
#[test]
fn 入口整改_导出请求显式非法参数拒绝与旧号失效() {
    let path = 建账导入应收("入口导出参数");
    let dir = 五阶唯一目录("入口整改导出参数");
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session {
        path: path.clone(),
        db: Some(db::open(&path).unwrap()),
        ..Default::default()
    };
    let job = Desk::default();
    let rid = 真实计算(&mut s, &job);
    {
        let db = s.db.as_ref().unwrap();
        let req = super::aging_export_request(db, &json!({})).unwrap();
        assert_eq!(req["resultId"], rid.as_str(), "{req}");
        assert_eq!(req["cutoffDate"], "2026-12-31", "{req}");
        let req = super::aging_export_request(db, &json!({"resultId": rid})).unwrap();
        assert_eq!(req["resultId"], rid.as_str(), "{req}");
        assert_eq!(req["cutoffDate"], "2026-12-31", "{req}");
        let req = super::aging_export_request(db, &json!({"cutoffDate":"2026-12-31"})).unwrap();
        assert_eq!(req["resultId"], rid.as_str(), "{req}");
        for (bad, needle) in [
            (json!({"resultId":""}), "resultId"),
            (json!({"resultId":"   "}), "resultId"),
            (json!({"resultId":12}), "resultId"),
            (json!({"resultId":null}), "resultId"),
            (json!({"resultId":true}), "resultId"),
            (json!({"resultId":"旧编号"}), "不符或已失效"),
            (json!({"cutoffDate":""}), "cutoffDate"),
            (json!({"cutoffDate":"   "}), "cutoffDate"),
            (json!({"cutoffDate":20261231}), "cutoffDate"),
            (json!({"cutoffDate":null}), "cutoffDate"),
            (json!({"cutoffDate":"2026-06-30"}), "截止日"),
        ] {
            let e = super::aging_export_request(db, &bad)
                .expect_err(&format!("{bad} 必须拒绝"))
                .to_string();
            assert!(e.contains(needle), "{bad} → {e}");
        }
    }
    let bad_path = dir.join("非法参数.xlsx");
    let err = s
        .act(
            "agingExport",
            json!({"path":bad_path,"resultId":"   ","cutoffDate":"2026-12-31"}),
            &job,
        )
        .unwrap_err()
        .to_string();
    assert!(err.contains("resultId"), "{err}");
    assert!(!bad_path.exists(), "非法参数拒绝后不得产生文件");
    assert!(五阶无临时残留(&dir));

    s.db.as_ref().unwrap().execute_batch(
        "CREATE TRIGGER fail_export_delete_entry BEFORE DELETE ON analysis_results
         WHEN old.kind='账龄' BEGIN SELECT RAISE(ABORT,'模拟清理失败'); END;",
    ).unwrap();
    let summary = s
        .act("config", json!({"key":"1122","rule":"客户"}), &job)
        .unwrap();
    assert!(summary["agingWarning"].as_str().is_some(), "{summary}");
    assert!(crate::aging::store::read_header(s.db.as_ref().unwrap()).unwrap().is_some());
    for args in [
        json!({"resultId": rid, "cutoffDate":"2026-12-31"}),
        json!({}),
    ] {
        assert!(
            super::aging_export_request(s.db.as_ref().unwrap(), &args).is_err(),
            "失效旧结果必须拒绝：{args}"
        );
    }
}
