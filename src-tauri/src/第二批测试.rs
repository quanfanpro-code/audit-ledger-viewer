use super::*;

#[test]
fn 制度有效期与未来年度导入() {
    for y in [2027, 2030] {
        let mut c = fresh();
        save(&mut c, vec![journal(y * 100 + 1, 10)]);
        let x = reports::run(&mut c, &json!({"from":y*100+1,"to":y*100+1})).unwrap();
        assert_eq!(x["version"], GEN);
        assert_eq!(find(&x, "income", "净利润")[1], "10.00");
        assert!(reports::validate("民非·2026新制度", y).is_ok());
    }
    assert!(reports::validate("民非·原制度", 2026).is_err());
    assert!(reports::validate(GEN, 2016).is_err());
}

#[test]
fn 同口径损益借贷分别核对() {
    for (dr, cr, bad) in [(0, 100, false), (0, 101, true), (1, 100, true)] {
        let mut c = book(&[
            ("6001", "营业收入", 0, dr, cr),
            ("1002", "银行存款", 0, cr, dr),
        ]);
        post(&mut c,"202601,2026-01-01,记,1,6001,营业收入,销售,,100\n202601,2026-01-01,记,1,1002,银行存款,收,100,");
        let x = report(&mut c, GEN);
        assert_eq!(x["incomePending"], bad, "{dr}/{cr} {}", x["warnings"]);
    }
    let mut c = book(&[("6001", "营业收入", 0, 0, 100)]);
    assert_eq!(find(&report(&mut c, GEN), "income", "净利润")[1], "100.00");
}

#[test]
fn 常用别名与制度差异() {
    for (name, item) in [
        ("低值易耗品", "存货"),
        ("包装物", "存货"),
        ("在途物资", "存货"),
        ("委托加工物资", "存货"),
        ("营业税金及附加", "税金及附加"),
        ("应收股利", "其他应收款"),
        ("应收利息/已到期尚未领取", "其他应收款"),
    ] {
        let mut c = book(&[("9999", name, 0, 10, 0)]);
        assert_eq!(
            report(&mut c, GEN)["accounts"]["9999"]["item"],
            item,
            "{name}"
        );
    }
    let mut c = book(&[
        ("1132", "应收利息", 10, 0, 0),
        ("1131", "应收股利", 10, 0, 0),
    ]);
    assert_eq!(
        report(&mut c, "小企业会计准则")["accounts"]["1132"]["item"],
        "应收利息"
    );
    let x = report(&mut c, GEN);
    assert!(x["accounts"]["1132"].is_null());
    assert_eq!(find(&x, "balance", "资产合计")[2], "20.00");
    assert_eq!(find(&x, "balance", "待分配资产")[2], "10.00");
    assert_eq!(find(&x, "balance", "权益合计")[2], "0.00");
    assert_eq!(find(&x, "balance", "负债合计")[2], "0.00");
}

#[test]
#[ignore = "三套实账六模块冒烟验收"]
fn 三套实账六模块() {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap())
        .join("Temp/v165_smoke")
        .join(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs()
                .to_string(),
        );
    fs::create_dir_all(&dir).unwrap();
    let cd =
        PathBuf::from(std::env::var_os("LEDGER_SMOKE_DIR_A").expect("请设置 LEDGER_SMOKE_DIR_A"));
    let tz =
        PathBuf::from(std::env::var_os("LEDGER_SMOKE_DIR_B").expect("请设置 LEDGER_SMOKE_DIR_B"));
    let lz =
        PathBuf::from(std::env::var_os("LEDGER_SMOKE_DIR_C").expect("请设置 LEDGER_SMOKE_DIR_C"));
    let files_a: Vec<String> = std::env::var("LEDGER_SMOKE_FILES_A")
        .expect("请设置 LEDGER_SMOKE_FILES_A")
        .split(';')
        .map(str::to_owned)
        .collect();
    let prefix_b = std::env::var("LEDGER_SMOKE_PREFIX_B").expect("请设置 LEDGER_SMOKE_PREFIX_B");
    let prefix_c = std::env::var("LEDGER_SMOKE_PREFIX_C").expect("请设置 LEDGER_SMOKE_PREFIX_C");
    let mut all_ok = true;
    for (company, folder, years) in [
        (
            "样本A",
            &cd,
            vec![(2026, 10, 1204, 7391, 83, 10, 3, "18897659.83")],
        ),
        (
            "样本B",
            &tz,
            vec![(2026, 11, 8934, 40226, 362, 11, 8, "-12856836.05")],
        ),
        (
            "样本C",
            &lz,
            vec![
                (2025, 12, 2861, 15788, 136, 13, 2, "5895330.90"),
                (2026, 12, 3516, 16195, 164, 11, 0, "369508.48"),
            ],
        ),
    ] {
        let mut ok = true;
        macro_rules! 核对 {
            ($condition:expr) => {
                if !$condition {
                    println!(
                        "验收失败 {company} 第{}行 {}",
                        line!(),
                        stringify!($condition)
                    );
                    ok = false;
                }
            };
        }
        let path = dir.join(format!("{company}.auditbook"));
        println!("建账 {}", path.display());
        let mut c = db::open(&path).unwrap();
        for (y, ..) in &years {
            let files: Vec<String> = if company == "样本A" {
                files_a.clone()
            } else {
                let prefix = if company == "样本B" {
                    &prefix_b
                } else {
                    &prefix_c
                };
                ["科目余额表", "序时账"]
                    .iter()
                    .map(|s| format!("{y}年_{prefix}_{s}.xlsx"))
                    .collect()
            };
            let sheets = files
                .iter()
                .flat_map(|f| read(&folder.join(f)).unwrap())
                .collect();
            let mut b = Batch::new(&c, sheets).unwrap();
            let preview = b.preview(&mut c).unwrap();
            println!(
                "试算 {y} 待查={} 期间={} 排除={} 映射={}",
                preview["failed"], preview["totals"], preview["excluded"], preview["mapping"]
            );
            b.commit(&mut c, "补新").unwrap();
        }
        let workers = db::resources::budget().workers;
        let job = counterpart::jobs::Job::default();
        let start = std::time::Instant::now();
        job.start(path.clone(), String::new(), None);
        loop {
            let status = job.status();
            if status.starts_with("已完成") {
                break;
            }
            assert!(
                !status.contains("停止") && start.elapsed().as_secs() < 300,
                "{status}"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let seconds = start.elapsed().as_secs_f64();
        let stats = sets(
            &c,
            "WITH z AS (SELECT DISTINCT v FROM entries JOIN closing USING(id) WHERE amt<>0)
            SELECT count(DISTINCT v),count(*),count(*) FILTER(WHERE why LIKE '%搜索超时%'),
            count(DISTINCT v) FILTER(WHERE v IN z) FROM allocation WHERE why LIKE '%待核%'",
        )
        .unwrap();
        let missing = scalar(
            &c,
            "WITH sides AS (SELECT i id,a n FROM allocation UNION ALL SELECT j,b FROM allocation),
            sums AS (SELECT id,sum(n) n FROM sides GROUP BY id)
            SELECT count(*) FROM entries LEFT JOIN sums USING(id)
            WHERE k='J' AND (n IS NULL OR n<>ifnull(dr,0)-ifnull(cr,0))",
        );
        println!("全量 {company} 并发上限={workers} 耗时={seconds:.3} 待核凭证/对/超时对/结转待核={stats:?} 未还原={missing}");
        let expected_vouchers: i64 = years.iter().map(|y| y.2 as i64).sum();
        let expected_lines: i64 = years.iter().map(|y| y.3 as i64).sum();
        核对!(scalar(&c, "SELECT count(DISTINCT v) FROM allocation") == expected_vouchers);
        核对!(
            scalar(
                &c,
                "SELECT count(*) FROM entries WHERE k='J' AND (ifnull(dr,0)<>0)<>(ifnull(cr,0)<>0)"
            ) == expected_lines
        );
        核对!(missing == 0 && stats[0][3] == "0");
        核对!(company != "样本B" || seconds <= 90.0);
        let mut snapshots = vec![];
        for (y, last, vc, jc, bc, cc, rc, expected) in years {
            let from = y * 100 + 1;
            let to = y * 100 + last;
            let data = |s: &str| sets(&c, &s.replace("@y", &y.to_string())).unwrap();
            let count = |s: &str| scalar(&c, &s.replace("@y", &y.to_string()));
            let source=data("select k,min(firstp),max(p),count(*),count(distinct v) from entries where p/100=@y group by k order by k");
            let issues =
                data("select item,status,count(*) from issues where p/100=@y group by item,status");
            println!("{company} {y} 来源 {source:?} 体检 {issues:?}");
            for row in data("select p,item,status,code,v,result from issues where p/100=@y and status in ('有差异','待核实','未执行') order by p,item,code,line") {println!("体检明细 {row:?}");}
            let codes = data("select distinct code from entries where p/100=@y and k='B'");
            let parents = db::balance::parents(codes.iter().map(|v| v[0].as_str()));
            let leaves = codes
                .iter()
                .filter(|r| !parents.contains(r[0].as_str()))
                .count();
            let unbalanced=count("select count(*) from (select v from entries where k='J' and p/100=@y group by v having sum(ifnull(dr,0))<>sum(ifnull(cr,0)))");
            let red = data("select code from issues where p/100=@y and item='红冲归零'");
            let cross=data("select code,result from issues where p/100=@y and item='跨年衔接' and status='有差异' order by code");
            println!("末级 {leaves} 不平凭证 {unbalanced} 红冲 {red:?} 跨年 {cross:?}");
            核对!(
                leaves == bc
                    && unbalanced == 0
                    && red.len() == rc
                    && source
                        .iter()
                        .all(|r| r[1] == from.to_string() && r[2] == to.to_string())
            );
            核对!(count("select count(*) from issues where p/100=@y and item in ('账表发生核对','辅助余额核对') and status in ('待核实','有差异')")==0);
            if company == "样本C" && y == 2026 {
                核对!(
                    cross
                        == [
                            ["1123.01", "金额变化 26950.00"],
                            ["1221.02.01", "金额变化 481.00"],
                            ["2202", "金额变化 -26950.00"],
                            ["2203", "金额变化 66764.00"],
                            ["2205", "金额变化 -66764.00"],
                            ["2241.04", "新增 -481.00"],
                        ]
                );
            }
            let qy = |page| Query {
                from,
                to,
                full: true,
                level: 99,
                ..q(page)
            };
            let tab = query(&c, &qy("余额")).unwrap();
            let totals = &tab.meta["fullTotals"];
            let journal = query(&c, &qy("序时账")).unwrap();
            let aux = query(&c, &qy("辅助余额")).unwrap();
            let detail = query(
                &c,
                &Query {
                    code: "6001".into(),
                    ..qy("明细")
                },
            )
            .unwrap();
            println!(
                "余额 {} 底栏 {totals} 序时账 {} 明细 {} 辅助余额 {}",
                tab.len(),
                journal.len(),
                detail.len(),
                aux.len()
            );
            核对!(
                journal.len() == jc
                    && detail.len() > 0
                    && aux.len() > 0
                    && totals["parentChildUnchecked"] == json!([])
                    && [
                        "balanced",
                        "openingBalanced",
                        "movementBalanced",
                        "closingBalanced",
                    ]
                    .iter()
                    .all(|k| totals[*k] == true)
            );
            for r in red {
                let d = query(
                    &c,
                    &Query {
                        code: r[0].clone(),
                        exact_code: true,
                        ..qy("明细")
                    },
                )
                .unwrap();
                println!(
                    "红冲联查 {} {} 行 末笔余额 {:?}",
                    r[0],
                    d.len(),
                    d.ids.last()
                );
                核对!(d.len() > 0 && d.ids.last().is_some_and(|v| v.1 == Some(0)));
            }
            let mut objects=data("select code,dims,dr,cr from entries where k='H' and p/100=@y and dims like '%未列明辅助项目' order by code");
            let placeholders = objects.len();
            if objects.is_empty() {
                objects=data("select code,dims,dr,cr from entries where k='H' and p/100=@y and (dr<>0 or cr<>0) order by code limit 1");
            }
            let (mut linked, mut dr, mut cr) = (0, 0i64, 0i64);
            for row in objects {
                let meta = aux
                    .row_meta
                    .get(&json!([row[0], row[1]]).to_string())
                    .unwrap_or(&Value::Null);
                let d = query(
                    &c,
                    &Query {
                        code: row[0].clone(),
                        aux: row[1].clone(),
                        exact_code: true,
                        exact_aux: true,
                        aux_keys: serde_json::from_value(meta["auxKeys"].clone())
                            .unwrap_or_default(),
                        aux_period_keys: serde_json::from_value(meta["auxPeriodKeys"].clone())
                            .unwrap_or_default(),
                        ..qy("辅助明细")
                    },
                )
                .unwrap();
                linked += d.len();
                dr += row[2].parse::<i64>().unwrap();
                cr += row[3].parse::<i64>().unwrap();
                println!("辅助联查 {} {} 行 借贷 {}/{}", row[0], d.len(), d.dr, d.cr);
                核对!(
                    d.len() > 0
                        && !d.read(&c, 0, 1).unwrap().is_empty()
                        && (d.dr, d.cr) == (row[2].parse().unwrap(), row[3].parse().unwrap())
                );
            }
            println!(
                "占位 {placeholders} 联查 {linked} 借贷 {}/{}",
                db::query::money(dr),
                db::query::money(cr)
            );
            if company == "样本A" {
                核对!(
                    (placeholders, linked, dr, cr) == (6, 48, 347375400, 347375400)
                        && source[1][3] == "906"
                );
            }
            let close=data("select why,count(distinct v),count(*) from closing join entries using(id) where p/100=@y group by why");
            let pending=count("select count(*) from closing join entries using(id) where p/100=@y and why like '%待核%'");
            let vouchers=data("select v,count(*),max(ifnull(amt,0)<>0) from entries left join closing using(id) where k='J' and p/100=@y group by v order by v");
            let closing_count = vouchers.iter().filter(|x| x[2] == "1").count();
            let mut split = 0;
            let mut reasons = std::collections::BTreeMap::new();
            let mut max = 0;
            let tx = c.unchecked_transaction().unwrap();
            for v in &vouchers {
                let rows = closing::voucher(&tx, &v[0]).unwrap();
                let pairs = counterpart::jobs::reverse(&tx, &rows, counterpart::SPLIT_MS).unwrap();
                counterpart::jobs::store(&tx, &v[0], &rows, &pairs, false).unwrap();
                split += pairs.len();
                for edge in &pairs {
                    *reasons.entry(edge.why).or_insert(0) += 1;
                }
                if v[2] == "1" {
                    max = max.max(rows.len());
                    核对!(pairs.iter().all(|p| !p.why.contains("待核")));
                    println!("结转 {} {} 行 拆分 {} 对", v[0], rows.len(), pairs.len());
                }
            }
            tx.commit().unwrap();
            println!("凭证 {} 结转 {closing_count} 最大 {max} 待核 {pending} {close:?} 对方科目 {split} 对 {reasons:?}",vouchers.len());
            核对!(vouchers.len() == vc && pending == 0 && closing_count == cc);
            if company == "样本B" {
                核对!(max==517 && count("select count(*) from entries left join closing using(id) where k='J' and p=202603 and no='00715' and ifnull(amt,0)=0")==2);
            }
            let args = json!({"from":from,"to":to,"readOnly":true});
            let x = reports::run(&mut c, &args).unwrap();
            println!(
                "报表 待分配={} 警告={} 勾稽={} 缺数={}/{} 资产负债表={} 利润表={}",
                x["pending"],
                x["warnings"],
                x["checks"],
                x["missingBalance"],
                x["missingIncome"],
                x["balance"],
                x["income"]
            );
            核对!(
                x["profit"] == expected
                    && find(&x, "balance", "平衡差额")[2] == "0.00"
                    && x["checks"][0][6] == "0.00"
            );
            if company == "样本A" {
                核对!(
                    find(&x, "income", "财务费用")[1] == "-3443734.61"
                        && x["accounts"]["122201"]["item"] == "其他应付款"
                        && x["accounts"]["5301"]["item"] == "开发支出"
                );
            }
            if company == "样本C" {
                核对!(x["accounts"]["5301.02.01"]["item"] == "开发支出");
            }
            let re = reports::run(
                &mut c,
                &json!({"from":from,"to":to,"readOnly":true,"reclass":true}),
            )
            .unwrap();
            let lines = re["detail"].as_array().unwrap();
            let amt = lines
                .iter()
                .filter(|v| v["include"] == true && v["point"] == to)
                .map(|v| reports::val(v["amount"].as_str().unwrap()).unwrap())
                .sum();
            println!(
                "重分类 明细 {} 期末纳入 {} 期末金额 {} 待核 {} 警告 {} 差额 {}",
                lines.len(),
                lines
                    .iter()
                    .filter(|v| v["include"] == true && v["point"] == to)
                    .count(),
                db::query::money(amt),
                lines.iter().filter(|v| v["pending"] == true).count(),
                re["warnings"],
                find(&re, "balance", "平衡差额")
            );
            核对!(re["profit"] == expected);
            let a = json!({"mode":"多年度比较","first":y,"last":y,"kind":1,"batch":true});
            let s = analysis::Suite::build(&mut c, &a).unwrap();
            let annual = &s.options["annual"][0];
            println!(
                "分析 {} 张 期间 {} 总览 {} 提示 {} {}",
                s.sheets.len(),
                s.periods[0].label,
                annual["coverage"],
                s.options["notices"],
                annual["warnings"]
            );
            核对!(
                s.sheets.len() == 10
                    && s.periods[0].ok
                    && annual["months"].as_array().unwrap().len() == last as usize
            );
            let file = dir.join(format!("{company}{y}分析.xlsx"));
            fs::write(
                &file,
                analysis::excel::render(&s.graph, &s.sheets, &a, |_| Ok(())).unwrap(),
            )
            .unwrap();
            let sheets = read(&file).unwrap();
            for sheet in &s.sheets {
                let out = sheets.iter().find(|v| v.sheet == sheet.title).unwrap();
                let mut values = 0;
                let mut missing = std::collections::BTreeSet::new();
                for (i, row) in sheet.rows.iter().enumerate() {
                    for (j, &id) in row.iter().enumerate() {
                        let n = &s.graph.0[id];
                        if let Some(v) = n.value {
                            values += 1;
                            let actual = &out.rows[i + 2][j + 1];
                            if !actual
                                .parse::<f64>()
                                .is_ok_and(|a| (v - a).abs() <= 1e-6 * v.abs().max(1.))
                            {
                                println!(
                                    "导出差异 {} {} {i}/{j} {actual} 期望 {v}",
                                    sheet.title, sheet.names[i]
                                );
                                ok = false;
                            }
                            if sheet.names[i] == "净利润" && sheet.roles[j] == "value" {
                                核对!(
                                    (v * 100.).round()
                                        == (expected.parse::<f64>().unwrap() * 100.).round()
                                );
                            }
                        } else if format!("{:?}", n.state) == "缺依据" {
                            missing.insert(format!("{} {}", sheet.names[i], n.reason));
                        }
                    }
                }
                println!(
                    "分析表 {} {} 行 数值回读 {values} 缺依据 {missing:?}",
                    sheet.title,
                    sheet.names.len()
                );
                核对!(values > 0);
            }
            let months = monthly::read(
                &c,
                &json!({"from":from,"to":to,"mode":"continuous","code":"6001,6603"}),
            )
            .unwrap();
            let mut profit = 0;
            let mut month_values = vec![];
            let mut fee = 0;
            for p in from..=to {
                let r = reports::run(&mut c, &json!({"from":p,"to":p,"readOnly":true})).unwrap();
                let f = find(&r, "income", "财务费用")[1].as_str().unwrap();
                println!(
                    "月度 {p} 利润 {} 财务费用 {f} 待映射 {} 警告 {} 缺数 {}/{}",
                    r["profit"],
                    r["pending"],
                    r["warnings"],
                    r["missingBalance"],
                    r["missingIncome"]
                );
                month_values.push(r["profit"].clone());
                核对!(r["profit"].is_string());
                profit += reports::val(r["profit"].as_str().unwrap_or("")).unwrap();
                fee += reports::val(f).unwrap();
            }
            println!(
                "月度 {} 月 {} 行 合计利润 {} 财务费用 {}",
                last,
                months["rows"].as_array().unwrap().len(),
                db::query::money(profit),
                db::query::money(fee)
            );
            核对!(
                months["periods"].as_array().unwrap().len() == last as usize
                    && db::query::money(profit) == expected
                    && find(&x, "income", "财务费用")[1] == db::query::money(fee)
            );
            let trend = analysis::Suite::build(
                &mut c,
                &json!({"kind":6,"mode":"环比分析","from":from,"to":to}),
            )
            .unwrap();
            let chart = trend.data();
            let i = chart["names"]
                .as_array()
                .unwrap()
                .iter()
                .position(|v| v == "净利润")
                .unwrap();
            for (index, n) in month_values.iter().enumerate() {
                let j = chart["columns"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .position(|v| v == index)
                    .unwrap();
                let value = chart["rows"][i][j][1].as_f64().unwrap();
                核对!(
                    (value * 10000.).round() as i64 == reports::val(n.as_str().unwrap()).unwrap()
                );
                let id = chart["rows"][i][j][0].as_u64().unwrap() as usize;
                let explanation = trend.explain(id).unwrap();
                核对!(explanation["sources"]
                    .as_array()
                    .is_some_and(|v| !v.is_empty()));
            }
            println!("环比图表与净利润逐月联查 {} 月", month_values.len());
            snapshots.push((args, x, tab.meta, months));
            println!("年度核对至此 {ok}");
        }
        if company == "样本C" {
            let cmp =
                analysis::Suite::build(&mut c, &json!({"mode":"多年度比较","kind":6})).unwrap();
            核对!(cmp.periods.len() == 2 && cmp.periods[1].prior == Some(0));
            println!("跨年比较 {:?}", cmp.periods);
        }
        let saved = dir.join(format!("{company}保存.auditbook"));
        db::pack(&c, &saved).unwrap();
        drop(c);
        for round in 1..=2 {
            let mut c = db::open(&saved).unwrap();
            for (a, x, meta, months) in &snapshots {
                let from = a["from"].as_i64().unwrap();
                let to = a["to"].as_i64().unwrap();
                let r = reports::run(&mut c, a).unwrap();
                let table = query(
                    &c,
                    &Query {
                        from,
                        to,
                        full: true,
                        level: 99,
                        ..q("余额")
                    },
                )
                .unwrap();
                let m = monthly::read(
                    &c,
                    &json!({"from":from,"to":to,"mode":"continuous","code":"6001,6603"}),
                )
                .unwrap();
                let same = r == *x && table.meta == *meta && m == *months;
                println!("{company} {to} 保存重开 {round} 幂等 {same}");
                核对!(same);
            }
        }
        all_ok &= ok;
    }
    assert!(all_ok);
}

#[test]
fn 内部往来与研发转出() {
    for (amount, item) in [(-76, "其他应付款"), (76, "其他应收款")] {
        let mut c = book(&[
            ("122201", "内部往来/甲", amount, 0, 0),
            ("5301", "研发支出", 10, 30, 20),
            ("6602", "管理费用", 0, 20, 0),
            ("1002", "银行存款", 0, 0, 30),
        ]);
        post(&mut c,"202601,2026-01-01,记,1,5301,研发支出,支出,30,\n202601,2026-01-01,记,1,1002,银行存款,支付,,30\n202601,2026-01-01,记,2,5301,研发支出,转出,,20\n202601,2026-01-01,记,2,6602,管理费用,转入,20,");
        let x = report(&mut c, GEN);
        assert_eq!(x["accounts"]["122201"]["item"], item);
        assert_eq!(x["profit"], "-20.00");
        assert_eq!(find(&x, "balance", "开发支出")[2], "20.00");
        assert!(x["warnings"].to_string().contains("资本化条件"));
    }
}

#[test]
fn 年度比较按实际覆盖并保留中间缺月() {
    for gap in [0, 4] {
        let mut c = fresh();
        save(
            &mut c,
            (1..=10)
                .filter(|m| *m != gap)
                .map(|m| {
                    let mut s = journal(202600 + m, 10);
                    s.file = format!("序时账{m}");
                    s
                })
                .collect(),
        );
        let s = analysis::Suite::build(&mut c, &json!({"kind":1,"mode":"多年度比较"})).unwrap();
        let a = &s.options["annual"][0];
        assert_eq!(a["months"].as_array().unwrap().len(), 10);
        assert_eq!(a["ranges"], json!([[202601, 202610]]));
        assert_eq!(a["coverage"]["ok"], true);
        assert_eq!(
            scalar(&c, "SELECT count(*) FROM entries WHERE p=202604 AND k='J'") > 0,
            gap == 0
        );
        assert!(s.periods[0].label.starts_with("2026年1—10月"));
    }
}

#[test]
fn 利润分配明细提取盈余公积() {
    let mut c = book(&[
        ("4104", "利润分配", -100, 10, 0),
        ("4104.01", "提取法定盈余公积", -100, 10, 0),
        ("4101", "盈余公积", 0, 0, 10),
    ]);
    post(&mut c,"202601,2026-01-01,记,1,4104.01,提取法定盈余公积,提取,10,\n202601,2026-01-01,记,1,4101,盈余公积,提取,,10");
    let x = report(&mut c, GEN);
    assert_eq!(x["checks"][0][3], "-10.00");
    assert_eq!(x["checks"][0][6], "0.00");
}

#[test]
fn 辅助维度部分相同且主账已核平不扣小计() {
    let mut c = fresh();
    save(
        &mut c,
        vec![
            sheet(
                "余额",
                "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额,部门,项目
202601,6602,管理费用,0,20,20,0,,
202601,6602,管理费用,0,10,10,0,综合部,甲
202601,6602,管理费用,0,10,10,0,综合部,",
            ),
            sheet(
                "序时账",
                "日期,凭证号,科目编码,科目名称,借方,贷方,部门,项目
20260101,1,6602,管理费用,10,0,综合部,甲
20260101,1,6602,管理费用,0,10,综合部,甲
20260101,2,6602,管理费用,10,0,综合部,
20260101,2,6602,管理费用,0,10,综合部,",
            ),
        ],
    );
    assert_eq!(
        scalar(
            &c,
            "select count(*) from issues where item='辅助余额核对' and status='已相符'"
        ),
        1
    );
    assert_eq!(query(&c, &q("辅助余额")).unwrap().len(), 2);
}

#[test]
fn 损益待核仍保留凭证和发生轨迹() {
    let mut c = fresh();
    post(&mut c,"202601,2026-01-01,记,1,6001,营业收入,销售,,100\n202601,2026-01-01,记,1,1002,银行存款,收,100,");
    c.execute_batch(
        "INSERT OR REPLACE INTO closing SELECT id,0,'损益待核',0 FROM entries WHERE code='6001'",
    )
    .unwrap();
    let x = report(&mut c, GEN);
    assert_eq!(x["incomePending"], true);
    assert_eq!(x["pendingVouchers"]["6001"].as_array().unwrap().len(), 1);
    assert!(x["trace"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r[1] == "6001" && r[4] == "-100.00" && r[6] == "-100.00" && r[3] == ""));
}

#[test]
fn 标准未列明占位不属于无法拆分的原文() {
    let mut c = fresh();
    save(
        &mut c,
        vec![sheet(
            "余额",
            "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额,辅助
202601,1801,长期待摊费用,0,10,0,10,未列明辅助项目",
        )],
    );
    assert_eq!(scalar(&c, "select count(*) from entries where k='H'"), 1);
    assert_eq!(
        scalar(&c, "select count(*) from issues where item='辅助待核'"),
        0
    );
}

#[test]
fn 综合结转双行本年利润及同月补转矩阵() {
    for size in [10, 100, 500, 1000] {
        let n = size / 2 - 1;
        let mut j = format!(
            "日期,凭证号,科目编码,科目名称,借方,贷方
20260101,1,6001,营业收入,0,{}
20260101,1,6602,管理费用,{n},0
20260101,1,1002,银行存款,{},0",
            n * 2 + 3,
            n + 3
        );
        for _ in 0..n {
            j.push_str("\n20260131,2,6001,营业收入,2,0\n20260131,2,6602,管理费用,0,1");
        }
        j.push_str(&format!(
            "
20260131,2,4103,本年利润,0,{}
20260131,2,4103,本年利润,{n},0
20260131,3,4103,本年利润,0,3
20260131,3,6001,营业收入,3,0",
            n * 2
        ));
        let mut c = fresh();
        save(&mut c, vec![sheet("序时账", &j)]);
        assert_eq!(
            scalar(&c, "select count(*) from closing where amt<>0"),
            size + 2
        );
        assert_eq!(
            scalar(&c, "select count(*) from closing where why like '%待核%'"),
            0
        );
        assert_eq!(report(&mut c, GEN)["profit"], format!("{}.00", n + 3));
    }
}

#[test]
fn 占位辅助不受另一个已红冲归零的部门影响() {
    let mut c = fresh();
    save(
        &mut c,
        vec![
            sheet(
                "序时账",
                "日期,凭证号,科目编码,科目名称,借方,贷方,部门
20260101,1,671199,营业外支出,3,0,
20260101,1,671199,营业外支出,0,3,
20260101,2,671199,营业外支出,1,0,公司
20260101,2,671199,营业外支出,-1,0,公司",
            ),
            sheet(
                "余额",
                "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额,部门
202601,671199,营业外支出,0,3,3,0,
202601,671199,营业外支出,0,3,3,0,未列明辅助项目",
            ),
        ],
    );
    let d = query(
        &c,
        &Query {
            from: 202601,
            to: 202601,
            code: "671199".into(),
            aux: "部门:未列明辅助项目".into(),
            exact_aux: true,
            ..q("辅助明细")
        },
    )
    .unwrap();
    assert_eq!((d.len(), d.dr, d.cr), (2, 30000, 30000));
}

#[test]
fn 自定义资产名称优先于相冲的编码且保留其他报表() {
    let mut c = book(&[
        ("660201", "待定金融资产", 0, 20, 0),
        ("6001", "营业收入", 0, 0, 20),
    ]);
    let x = report(&mut c, GEN);
    assert_eq!(x["profit"], "20.00");
    assert_eq!(find(&x, "balance", "资产合计")[2], "20.00");
    assert_eq!(find(&x, "balance", "权益合计")[2], "20.00");
    assert_eq!(find(&x, "balance", "负债合计")[2], "0.00");
    assert_eq!(find(&x, "balance", "平衡差额")[2], "0.00");
}

#[test]
fn 其他未列户余额未知时保留已核实客户的反向余额() {
    let mut c = fresh();
    save(
        &mut c,
        vec![
            sheet(
                "余额",
                "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额,客户
202601,1122,应收账款,-10,0,0,-10,
202601,1122,应收账款,-10,0,0,-10,甲",
            ),
            sheet(
                "序时账",
                "日期,凭证号,科目编码,科目名称,借方,贷方,客户
20260101,1,1122,应收账款,1,0,乙
20260101,1,1122,应收账款,-1,0,乙
20260101,2,1122,应收账款,1,0,丙
20260101,2,1122,应收账款,-1,0,丙",
            ),
        ],
    );
    let x = reports::run(&mut c, &json!({"from":202601,"to":202601,"reclass":true})).unwrap();
    assert_eq!(x["reliability"]["1122"]["reclass"], "缺依据");
    assert!(x["detail"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["object"] == "客户:甲"
            && row["include"] == true
            && row["amount"] == "10.00"));
}
