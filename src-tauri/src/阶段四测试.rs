use super::*;
use serde_json::json;
#[test]
fn 分页三层表头() {
    let mut c = fresh();
    let s=sheet("凭证", "公司：甲\n账簿：主\n日期：2026年1月\n币种：人民币\n凭证信息,,,科目,,本期发生额,\n记账日期,凭证编号,摘要,代码,名称,借方,贷方\n,,,,,本币金额,本币金额\n20260101,01,本页小计,1002,银行存款,50,\n,,过次页,,,50,\n凭证信息,,,科目,,本期发生额,\n记账日期,凭证编号,摘要,代码,名称,借方,贷方\n,,,,,本币金额,本币金额\n,,承前页,,,50,\n20260101,01,收款,6001,主营业务收入,,50\n,,本页小计,,,50,50\n,,本年累计,,,50,50\n,,本月合计,,,50,50");
    save(&mut c, vec![s]);
    assert_eq!(scalar(&c, "SELECT count(*) FROM entries"), 2);
    assert_eq!(scalar(&c, "SELECT sum(line) FROM entries"), 22);
}
#[test]
fn 假表合并() {
    let p = path("xls");
    fs::write(&p,"<table><tr><th rowspan='2'>科目</th><th colspan='2'>余额</th></tr><tr><td>借</td><td>贷</td></tr></table>").unwrap();
    let s = read(&p).unwrap();
    assert_eq!(s[0].merges.len(), 2);
    assert_eq!(s[0].rows[1][1], "借");
}
#[test]
fn 资源与版本() {
    let version = env!("CARGO_PKG_VERSION");
    assert!(!version.is_empty());
    for config in [
        include_str!("../../package.json"),
        include_str!("../../package-lock.json"),
        include_str!("../tauri.conf.json"),
    ] {
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(config).unwrap()["version"],
            version
        );
    }
    let c = fresh();
    assert!(scalar(&c, "pragma cache_size") <= -8192);
    let budget = db::resources::budget();
    assert!(budget.workers >= 1 && budget.mib >= 8);
}
#[test]
fn 产品与项目() {
    let mut c = fresh();
    save(&mut c,vec![sheet("序时账",&format!("{}\n甲,主,202601,20260101,记,1,1002,银行存款,销售,100,,,,,\n甲,主,202601,20260101,记,1,6001,主营业务收入,销售,,100,甲产品,乙项目,\n甲,主,202601,20260101,记,2,6401,主营业务成本,成本,60,,甲产品,乙项目,\n甲,主,202601,20260101,记,2,1002,银行存款,成本,,60,,,",J.replace("客户,状态","产品,项目")))]);
    let s = analysis::Suite::build(&mut c, &json!({"from":202601,"to":202601,"kind":1})).unwrap();
    let t = &s.sheets[0];
    for name in ["产品：甲产品", "项目：乙项目"] {
        let i = t
            .names
            .iter()
            .position(|x| x.contains(name) && x.ends_with("毛利"))
            .expect("缺少辅助毛利");
        assert_eq!(s.graph.0[t.rows[i][0]].value, Some(40.));
    }
    assert_eq!(s.graph.0[t.rows[0][0]].value, Some(100.));
}
#[test]
fn 银行利差() {
    let mut c = fresh();
    save(&mut c,vec![sheet("序时账",&format!("{J}\n甲,主,202601,20260101,记,1,1002,银行存款,收款,90,,,,\n甲,主,202601,20260101,记,1,6011,利息收入,收款,,100,,,\n甲,主,202601,20260101,记,1,6411,利息支出,支出,10,,,,"))]);
    let v = reports::run(
        &mut c,
        &json!({"from":202601,"to":202601,"version":"银行·新准则"}),
    )
    .unwrap();
    assert!(v.to_string().contains("利息净收入"));
}

fn cpu() -> f64 {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn GetProcessTimes(h: isize, a: *mut u64, b: *mut u64, k: *mut u64, u: *mut u64) -> i32;
    }
    let (mut a, mut b, mut k, mut u) = (0, 0, 0, 0);
    unsafe {
        assert_ne!(
            GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut k, &mut u),
            0
        )
    }
    (k + u) as f64 / 1e7
}
fn measure<T>(name: &str, f: impl FnOnce() -> T) -> T {
    let (end, rx) = std::sync::mpsc::channel();
    let sampler = std::thread::spawn(move || {
        let mut peak = memory().0;
        while rx
            .recv_timeout(std::time::Duration::from_millis(20))
            .is_err_and(|e| e == std::sync::mpsc::RecvTimeoutError::Timeout)
        {
            peak = peak.max(memory().0);
        }
        peak
    });
    let start = cpu();
    let t = Instant::now();
    let out = f();
    let secs = t.elapsed().as_secs_f64();
    let cores = (cpu() - start) / secs;
    end.send(()).unwrap();
    let peak = sampler.join().unwrap().max(memory().0);
    println!(
        "{} {:.4}s CPU核 {:.3} 采样峰值 {} 工作集与峰值MiB {:?}",
        name,
        secs,
        cores,
        peak,
        memory()
    );
    out
}
#[test]
#[ignore = "性能05与扩展压力，单进程执行"]
fn 性能05与扩展() {
    use std::os::windows::fs::OpenOptionsExt;
    let big = std::env::var_os("LEDGER_5M").is_some();
    let years = if big { 10 } else { 2 };
    let n = 500000 * years;
    let sum = 1250125000i128 * 10000 * years as i128;
    let file = path("auditbook");
    let b = db::resources::budget();
    println!(
        "文件 {} 可用MiB {} 并发 {} 缓存MiB {}",
        file.display(),
        b.free,
        b.workers,
        b.mib
    );
    let mut c = db::open(&file).unwrap();
    let mut elapsed = 0.;
    let mut cpus = 0.;
    for year in 2017..2017 + years {
        let src = path("csv");
        let mut w = std::io::BufWriter::new(fs::File::create_new(&src).unwrap());
        writeln!(w, "{J}").unwrap();
        for i in 0..250000 {
            let m = 1 + i * 12 / 250000;
            let a = i % 10000 + 1;
            writeln!(
                w,
                "甲,主,{year}{m:02},{year}-{m:02}-01,记,{i:07},001,应收账款,销售,{a},,甲方,,"
            )
            .unwrap();
            writeln!(
                w,
                "甲,主,{year}{m:02},{year}-{m:02}-01,记,{i:07},6001,主营业务收入,销售,,{a},,,"
            )
            .unwrap();
        }
        w.flush().unwrap();
        drop(w);
        let start = cpu();
        let t = Instant::now();
        measure(&year.to_string(), || {
            let batch = preview(&mut c, read(&src).unwrap());
            batch.commit(&mut c, "补新").unwrap()
        });
        elapsed += t.elapsed().as_secs_f64();
        cpus += cpu() - start;
        println!(
            "累计 {:.3}s CPU核 {:.3} 主文件 {} 字节",
            elapsed,
            cpus / elapsed,
            fs::metadata(&file).unwrap().len()
        );
    }
    drop(c);
    println!("关闭后文件 {} 字节", fs::metadata(&file).unwrap().len());
    let to = (2016 + years) * 100 + 12;
    for cycle in 1..=if big { 5 } else { 1 } {
        println!("轮 {cycle}");
        let (mut c, t) = measure("重开含首屏", || {
            let c = db::open(&file).unwrap();
            let t = query(&c, &q("序时账")).unwrap();
            assert_eq!((t.len(), t.dr, t.cr), (n, sum, sum));
            assert_eq!(t.read(&c, 0, 512).unwrap().len(), 512);
            (c, Arc::new(t))
        });
        println!("总行数 {n} 借贷各 {} 元", sum / 10000);
        if cycle == 1 {
            measure("连续趋势", || {
                let s = analysis::Suite::build(
                    &mut c,
                    &json!({"from":201701,"to":to,"mode":"分月分季度","kind":8}),
                )
                .unwrap();
                let sheet = &s.sheets[0];
                assert_eq!(s.periods.len(), years * 12);
                for (j, p) in s.periods.iter().enumerate() {
                    let m = p.from as usize % 100;
                    let expected =
                        ((m - 1) * 250000usize).div_ceil(12)..(m * 250000usize).div_ceil(12);
                    let total = expected.map(|i| i % 10000 + 1).sum::<usize>();
                    let col = sheet.columns.iter().position(|&x| x == j).unwrap();
                    assert_eq!(s.graph.0[sheet.rows[0][col]].value, Some(total as f64));
                }
                println!("逐月收入 {} 项一致", s.periods.len());
            });
            let hit = measure("筛选排序", || {
                let hit = query(
                    &c,
                    &Query {
                        include: "销售".into(),
                        side: "借".into(),
                        sort: vec![(6, true), (0, false)],
                        ..q("序时账")
                    },
                )
                .unwrap();
                assert_eq!((hit.len(), hit.dr, hit.cr), (n / 2, sum, 0));
                hit.read(&c, 0, 512).unwrap();
                hit
            });
            {
                let mut keys = (0..n / 2)
                    .map(|k| {
                        (
                            std::cmp::Reverse(k % 10000 + 1),
                            k / 250000,
                            (k % 250000) * 12 / 250000,
                            k * 2 + 1,
                        )
                    })
                    .collect::<Vec<_>>();
                keys.sort_unstable();
                assert!(keys
                    .iter()
                    .zip(&hit.ids)
                    .all(|(k, row)| k.3 as i64 == row.0));
            }
            drop(hit);
            if big {
                for csv in [true, false] {
                    let dest = file.with_extension(if csv { "csv" } else { "xlsx" });
                    measure(if csv { "CSV" } else { "XLSX" }, || {
                        let sel = if csv {
                            exporter::Selection::new(&c, t.clone(), &[], "整表")
                        } else {
                            exporter::Selection::new(
                                &c,
                                t.clone(),
                                &[[0, 1, n - 1, 1], [0, 6, n - 1, 7]],
                                "选区",
                            )
                        }
                        .unwrap();
                        assert_eq!(sel.count, n);
                        fs::write(&dest, sel.render(&c, csv, |_| Ok(())).unwrap()).unwrap();
                        println!(
                            "导出 {} {} 字节",
                            dest.display(),
                            fs::metadata(&dest).unwrap().len()
                        );
                    });
                }
            } else {
                let job = counterpart::jobs::Job::default();
                measure("可选后台拆分", || {
                    job.start(file.clone(), String::new(), None);
                    loop {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                        let status = job.status();
                        if status.starts_with("已完成") {
                            println!("{status}");
                            break;
                        }
                        assert!(!status.contains("停止"), "{status}");
                    }
                });
                assert_eq!(
                    scalar(
                        &c,
                        "SELECT count(*) FROM allocation WHERE j=i+1 AND a=-b AND a>0"
                    ),
                    (n / 2) as i64
                );
                assert_eq!(scalar(&c, "SELECT sum(a) FROM allocation") as i128, sum);
            }
        }
        for year in if cycle == 1 {
            2017..2017 + years
        } else {
            2017..2018
        } {
            measure(&format!("切换{year}"), || {
                let y = year as i64 * 100;
                let a = query(
                    &c,
                    &Query {
                        from: y + 1,
                        to: y + 12,
                        ..q("序时账")
                    },
                )
                .unwrap();
                assert_eq!(
                    (a.len(), a.dr, a.cr),
                    (500000, 12501250000000, 12501250000000)
                );
                a.read(&c, 0, 512).unwrap();
            });
        }
        drop(t);
        drop(c);
        assert!(fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&file)
            .is_ok());
        println!(
            "独占通过 关闭后 {:?} SQLite未释放字节 {}",
            memory(),
            unsafe { rusqlite::ffi::sqlite3_memory_used() }
        );
    }
}

#[test]
fn 假表稀疏列与编码() {
    for (sep, enc) in [
        ("\t", encoding_rs::GBK),
        (",", encoding_rs::GB18030),
        (",", encoding_rs::UTF_8),
    ] {
        let p = path("xls");
        let raw = format!("科目编码{sep}科目名称{sep}期末余额\n001{sep}银行存款{sep}100");
        fs::write(&p, enc.encode(&raw).0).unwrap();
        assert_eq!(read(&p).unwrap()[0].rows[1][1], "银行存款");
    }
    let p = path("xls");
    fs::write(&p,r#"<Workbook xmlns:ss="urn:schemas-microsoft-com:office:spreadsheet"><Worksheet ss:Name="余额"><Table><Row ss:Index="2"><Cell ss:MergeAcross="1"><Data>科目</Data></Cell><Cell ss:Index="4"><Data>期末余额</Data></Cell></Row><Row><Cell/><Cell><Data>银行&amp;存款</Data></Cell></Row></Table></Worksheet></Workbook>"#).unwrap();
    let a = read(&p).unwrap();
    assert_eq!(a[0].sheet, "余额");
    assert_eq!(a[0].rows[1][3], "期末余额");
    assert_eq!(a[0].rows[2][1], "银行&存款");
    let bad = path("xls");
    fs::write(
        &bad,
        "<table><tr><td><table><tr><td>A</td><td>B</td></tr></table></td></tr></table>",
    )
    .unwrap();
    assert!(read(&bad)
        .err()
        .unwrap()
        .to_string()
        .contains("另存为 .xlsx"));
}

#[test]
fn 十三版两表() {
    let out = path("制度");
    fs::create_dir(&out).unwrap();
    println!("制度目录 {}", out.display());
    let samples = [
        (
            "一般企业·旧准则",
            "可供出售金融资产",
            "营业收入",
            "营业成本",
            "营业利润",
            80,
        ),
        (
            "一般企业·新准则",
            "合同资产",
            "营业收入",
            "营业成本",
            "营业利润",
            80,
        ),
        (
            "一般企业·2026列报",
            "使用权资产",
            "营业收入",
            "所得税费用",
            "持续经营利润",
            80,
        ),
        (
            "小企业会计准则",
            "短期投资",
            "营业收入",
            "营业成本",
            "营业利润",
            80,
        ),
        (
            "银行·旧准则",
            "发放贷款和垫款",
            "利息收入",
            "利息支出",
            "利息净收入",
            80,
        ),
        (
            "银行·新准则",
            "债权投资",
            "利息收入",
            "利息支出",
            "利息净收入",
            80,
        ),
        (
            "证券·旧准则",
            "结算备付金",
            "手续费及佣金收入",
            "手续费及佣金支出",
            "手续费及佣金净收入",
            80,
        ),
        (
            "证券·新准则",
            "融出资金",
            "手续费及佣金收入",
            "手续费及佣金支出",
            "手续费及佣金净收入",
            80,
        ),
        (
            "保险·旧准则",
            "应收保费",
            "保费收入",
            "分出保费",
            "已赚保费",
            80,
        ),
        (
            "保险·新准则",
            "保险合同资产",
            "保险服务收入",
            "保险服务费用",
            "保险服务业绩",
            80,
        ),
        (
            "民非·原制度",
            "受托代理资产",
            "捐赠收入",
            "业务活动成本",
            "收入合计",
            100,
        ),
        (
            "民非·2026新制度",
            "其他长期投资",
            "捐赠收入",
            "业务活动成本",
            "费用合计",
            20,
        ),
        (
            "农村集体经济组织",
            "生产性生物资产",
            "经营收入",
            "经营支出",
            "经营收益",
            80,
        ),
    ];
    assert_eq!(reports::VERSIONS.as_object().unwrap().len(), samples.len());
    for (v, asset, revenue, cost, subtotal, want) in samples {
        let mut c = fresh();
        let (year, net, equity) = if v.starts_with("民非") {
            (
                if v.contains("原") { 2025 } else { 2026 },
                "收支净额",
                "非限定性净资产",
            )
        } else if v.starts_with("农村") {
            (2026, "本年净收益", "未分配收益")
        } else {
            (2026, "净利润", "未分配利润")
        };
        let mut rows = B.to_owned();
        for (code, name, open, dr, cr) in [
            ("001", asset, 100, 100, 20),
            ("002", equity, -100, 0, 0),
            ("003", revenue, 0, 0, 100),
            ("004", cost, 0, 20, 0),
        ] {
            rows += &format!(
                "\n甲,主,{year}01,{code},{name},{open},{dr},{cr},{},,",
                open + dr - cr
            );
        }
        if v.starts_with("民非") {
            rows += &format!("\n甲,主,{year}01,005,限定性净资产,0,0,0,0,,")
        }
        save(&mut c, vec![sheet("余额", &rows)]);
        let a = reports::run(
            &mut c,
            &json!({"from":year*100+1,"to":year*100+1,"version":v}),
        )
        .unwrap();
        let find = |t: &str, k: &str| {
            a[t].as_array()
                .unwrap()
                .iter()
                .find(|x| x[0] == k)
                .unwrap_or_else(|| panic!("{v} 缺少{k}"))
                .as_array()
                .unwrap()
                .last()
                .unwrap()
                .as_str()
                .unwrap()
        };
        assert_eq!(find("balance", "平衡差额"), "0.00", "{v} {}", a["warnings"]);
        assert_eq!(find("balance", "资产合计"), "180.00");
        assert_eq!(find("balance", "权益合计"), "180.00");
        assert_eq!(find("income", net), "80.00", "{v}");
        assert_eq!(find("income", subtotal), format!("{want}.00"), "{v}");
        db::put(&c, &format!("制度:{year}"), v).unwrap();
        let category = if v.starts_with("民非") {
            "业务活动结构"
        } else if v.starts_with("农村") {
            "收益及收益分配结构"
        } else {
            "损益结构"
        };
        let den = match v {
            "保险·旧准则" => "已赚保费",
            "保险·新准则" => "保险服务收入",
            _ if v.starts_with("银行") => "利息净收入",
            _ if v.starts_with("证券") => "手续费及佣金净收入",
            _ if v.starts_with("民非") => "收入合计",
            _ if v.starts_with("农村") => "经营收入",
            _ => "营业收入",
        };
        let build = |c: &mut Connection, kind: i64, category: &str| {
            crate::analysis::Suite::build(c,&json!({"from":year*100+1,"to":year*100+1,"structureCategory":category,"kind":kind})).unwrap()
        };
        let s = build(&mut c, 0, category);
        let opts = &s.options["structure"];
        assert_eq!(opts["base"], den, "{v}");
        assert_eq!(opts["categories"].as_object().unwrap().len(), 5);
        let t = &s.sheets[0];
        let pos = t.names.iter().position(|s| s == den).unwrap();
        assert_eq!(s.graph.0[t.rows[pos][1]].value, Some(1.), "{v}");
        assert!(!t.names.iter().any(|k| k == "资产合计"));
        let t = build(&mut c, 0, "资本结构");
        let row = t.sheets[0].rows.last().unwrap();
        assert_eq!(t.graph.0[row[0]].value, Some(180.));
        assert_eq!(t.graph.0[row[1]].value, Some(1.));
        let t = build(&mut c, 8, "");
        assert_eq!(
            t.sheets[0].names,
            a["balance"]
                .as_array()
                .unwrap()
                .iter()
                .chain(a["income"].as_array().unwrap())
                .map(|r| r[0].as_str().unwrap())
                .collect::<Vec<_>>(),
            "{v}"
        );
        let t = build(&mut c, 0, "资产结构");
        let asset_order = a["balance"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r[0].as_str().unwrap())
            .filter(|k| t.sheets[0].names.iter().any(|n| n == k))
            .collect::<Vec<_>>();
        assert_eq!(t.sheets[0].names, asset_order);
        assert!(!t.sheets[0]
            .names
            .iter()
            .any(|s| s == "负债合计" || s == "平衡差额"));
        assert!(
            a["checks"]
                .as_array()
                .unwrap()
                .iter()
                .all(|x| x[6] == "0.00"),
            "{v} {}",
            a["checks"]
        );
        let mut tabs = vec![];
        for (k, title, headers) in [
            ("balance", "资产负债表", json!(["项目", "年初", "期末"])),
            (
                "income",
                a["title"].as_str().unwrap(),
                json!(["项目", "本期"]),
            ),
        ] {
            tabs.push(json!({"title":title,"headers":headers,"rows":a[k],"catalog":a["catalog"],"accounts":a["accounts"],"settings":a["settings"],"inputs":a["inputs"],"missingBalance":a["missingBalance"],"missingIncome":a["missingIncome"],"coverage":a["coverage"],"presentationParts":a["presentationParts"]}))
        }
        let file = out.join(format!("{v}.xlsx"));
        fs::write(&file, reports::workbook(&json!({"tables":tabs})).unwrap()).unwrap();
        let wb = read(&file).unwrap();
        assert_eq!(wb[0].sheet, "资产负债表");
        assert_eq!(wb[1].sheet, a["title"]);
        use calamine::Reader;
        let mut book = calamine::open_workbook_auto(&file).unwrap();
        let formulas = book.worksheet_formula("资产负债表").unwrap();
        // 期末合计与差额必须能跟随明细修改。
        for name in ["资产合计", "权益合计", "平衡差额"] {
            let i = wb[0].rows.iter().position(|r| r[0] == name).unwrap();
            let f = formulas.get_value((i as u32, 2)).unwrap();
            assert!(!f.is_empty(), "{v} {name}");
            if name == "平衡差额" {
                assert!(f.contains("ROUND("), "按账套四位金额精度消除重算尾差");
            }
        }
        assert!(wb[1]
            .rows
            .iter()
            .any(|r| r[0] == subtotal && r[1] == want.to_string()));
        println!("{v} {asset} {subtotal} {want} {net} 80 平衡和勾稽差额均为0");
    }
}

#[test]
fn y06_关闭时确认人工调整同步启用并保留对象键() {
    let mut c = fresh();
    save(&mut c,vec![
        sheet("余额","期间,科目编码,科目名称,期初余额,借方,贷方,期末余额\n202501,1221,其他应收款,-100,0,0,-100"),
        sheet("辅助余额","期间,科目编码,科目名称,期初余额,借方,贷方,期末余额,客户编码,客户名称\n202501,1221,其他应收款,-100,0,0,-100,001,甲")]);
    let mut a = json!({"from":202501,"to":202501,"reclass":true,"readOnly":true});
    let preview = reports::run(&mut c, &a).unwrap();
    let id = &preview["detail"][1]["id"];
    assert_eq!(id[2], "客户:001 甲");
    a = json!({"from":202501,"to":202501,"reclass":false,"edits":[{"id":id,"amount":"40","include":true}]});
    reports::run(&mut c, &a).unwrap();
    let r = reports::run(&mut c, &json!({"from":202501,"to":202501})).unwrap();
    assert_eq!(r["settings"]["enabled"], true);
    assert_eq!(r["detail"][1]["id"], *id);
    assert_eq!(r["detail"][1]["amount"], "40.00");
}

#[test]
fn 导出别名与重复页() {
    for (code, day, no, dr, cr) in [
        (
            "科目编码",
            "凭证日期",
            "凭证号",
            "借方本币金额",
            "贷方本币金额",
        ),
        (
            "科目代码",
            "过账日期",
            "凭证字号",
            "本位币借方",
            "本位币贷方",
        ),
        (
            "总账科目",
            "记账日期",
            "凭证编号",
            "借方发生额",
            "贷方发生额",
        ),
        (
            "G/L Account",
            "Posting Date",
            "Document Number",
            "Debit",
            "Credit",
        ),
    ] {
        let h = format!("公司,账簿,{day},{no},{code},科目名称,摘要,{dr},{cr}");
        let text=format!("核算组织：甲\n账簿：主\n币种：人民币\n{h}\n甲,主,20260101,12,1001,现金,本月合计,10,\n本页小计,,,,,,,10,\n{h}\n甲,主,20260101,12,6001,主营业务收入,收入,,10\n本年累计,,,,,,,10,10");
        let mut c = fresh();
        save(&mut c, vec![sheet("凭证", &text)]);
        let t = query(&c, &q("序时账")).unwrap();
        assert_eq!((t.len(), t.dr, t.cr), (2, 100000, 100000));
    }
    let mut c = fresh();
    save(&mut c,vec![sheet("SAP","BUKRS,RLDNR,BUDAT,BELNR,HKONT,SHKZG,DMBTR,SGTXT\n甲,主,20260102,001,1001,S,88,收款\n甲,主,20260102,001,6001,H,88,销售")]);
    assert_eq!(scalar(&c, "SELECT sum(cr) FROM entries"), 880000);
}
#[test]
fn 辅助拆分按原行核对() {
    for (n, want) in [(60, Some(40.)), (50, None)] {
        let mut c = fresh();
        let main=sheet("序时账","日期,凭证号,科目编码,科目名称,借方,贷方\n20260101,1,1002,银行存款,100,\n20260101,1,6001,主营业务收入,,100");
        let aux=sheet("辅助明细",&format!("日期,凭证号,科目编码,科目名称,借方,贷方,产品\n20260101,1,6001,主营业务收入,,40,甲\n20260101,1,6001,主营业务收入,,{n},乙"));
        save(&mut c, vec![main, aux]);
        let s =
            analysis::Suite::build(&mut c, &json!({"from":202601,"to":202601,"kind":1})).unwrap();
        let t = &s.sheets[0];
        assert_eq!(
            t.names
                .iter()
                .position(|x| x == "产品：甲·收入")
                .and_then(|i| s.graph.0[t.rows[i][0]].value),
            want
        );
        assert_eq!(s.graph.0[t.rows[0][0]].value, Some(100.));
    }
}

#[test]
fn 网页跨行实际试算与四字节编码() {
    let f = path("xls");
    let html = r#"<html><head><meta charset=gb18030></head><body><table><tr><td colspan=6>公司：甲</td></tr>
 <tr><th rowspan=2>日期</th><th rowspan=2>凭证号</th><th colspan=2>科目</th><th colspan=2>本期发生额</th></tr>
 <tr><th>代码</th><th>名称</th><th>借方</th><th>贷方</th></tr>
 <tr><td rowspan=2>20260101</td><td rowspan=2>0001</td><td>001</td><td>银行存款</td><td>200</td><td></td></tr>
 <tr><td>002</td><td>收入𠀀</td><td></td><td>200</td></tr></table></body></html>"#;
    let (data, _, err) = encoding_rs::GB18030.encode(html);
    assert!(!err);
    fs::write(&f, data).unwrap();
    let mut c = fresh();
    save(&mut c, read(&f).unwrap());
    let t = query(&c, &q("序时账")).unwrap();
    assert_eq!((t.len(), t.dr, t.cr), (2, 2000000, 2000000));
    assert_eq!(t.read(&c, 0, 2).unwrap()[1][3], "收入𠀀");
}
#[test]
fn 农集经营收益与所得税() {
    let mut c = fresh();
    let rows="期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202601,001,银行存款,0,125,25,100\n202601,002,经营收入,0,0,100,-100\n202601,003,补助收入,0,0,20,-20\n202601,004,投资收益,0,0,5,-5\n202601,005,管理费用,0,10,0,10\n202601,006,公益支出,0,10,0,10\n202601,007,所得税费用,0,5,0,5";
    save(&mut c, vec![sheet("余额", rows)]);
    let a = reports::run(
        &mut c,
        &json!({"from":202601,"to":202601,"version":"农村集体经济组织"}),
    )
    .unwrap();
    for (item, n) in [
        ("经营收益", "115.00"),
        ("收益总额", "105.00"),
        ("本年净收益", "100.00"),
    ] {
        assert!(
            a["income"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r[0] == item && r[1] == n),
            "{item}"
        );
    }
}

#[test]
fn 偏好原值样本() {
    let file = path("auditbook");
    let mut c = db::open(&file).unwrap();
    let s=sheet("序时账",&format!("{J}\n甲,主,202601,20260101,记,1,1002,银行存款,销售,1000000,0,,,\n甲,主,202601,20260101,记,1,6001,主营业务收入,销售,0,1000000,,,\n甲,主,202601,20260102,记,2,1002,银行存款,退回,-50000,0,,,\n甲,主,202601,20260102,记,2,6001,主营业务收入,退回,0,-50000,,,"));
    save(&mut c, vec![s]);
    let t = query(&c, &q("序时账")).unwrap();
    assert_eq!((t.len(), t.dr, t.cr), (4, 9500000000, 9500000000));
    println!("偏好样本 {}", file.display());
}

#[test]
fn f11_财务联查保留第二专栏() {
    let mut c = fresh();
    save(&mut c,vec![sheet("序时账","日期,凭证号,科目编码,科目名称,借方,贷方,项目\n20260101,1,1002,银行存款,100,,\n20260101,1,6001,主营业务收入,,100,甲")]);
    c.execute_batch("UPDATE entries SET dims='项目#2:003 丙' WHERE code='6001'")
        .unwrap();
    let s = analysis::Suite::build(&mut c, &json!({"from":202601,"to":202601,"kind":1})).unwrap();
    assert!(s
        .graph
        .0
        .iter()
        .flat_map(|n| &n.sources)
        .any(|v| v["dimFilters"] == json!([["项目#2", "003 丙"]])));
}
#[test]
#[ignore = "百万行目录单独计时"]
fn f12_百万行目录() {
    let file = path("auditbook");
    let c = db::open(&file).unwrap();
    c.execute_batch("WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i<999999)
 INSERT INTO entries(k,p,rawp,code,name,dims,dr,cr) SELECT 'J',202501+100*(i/500000),cast(202501+100*(i/500000) as text),CASE WHEN i%2=0 THEN '1122' ELSE '1123' END,'应收账款',printf('客户:%05d；项目:P%d；部门:D%d',i%100000,i%100,i%13),10000,0 FROM n").unwrap();
    assert_eq!(scalar(&c, "SELECT sum(dr) FROM entries"), 10000000000);
    drop(c);
    let mut s = crate::workspace::Session::default();
    s.db = Some(
        Connection::open_with_flags(&file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap(),
    );
    let desk = crate::workspace::Desk::default();
    let mut ask = |from, code: &str, keyword: &str, offset| {
        s.act("auxDirectory",json!({"q":{"page":"辅助明细","from":from,"code":code,"exactCode":true},"dim":"客户","keyword":keyword,"offset":offset}),&desk).unwrap()
    };
    let v = measure("首次", || ask(0, "", "", 0));
    assert_eq!(v["total"], 100000);
    assert_eq!(v["items"].as_array().unwrap().len(), 200);
    assert_eq!(ask(0, "", "", 200)["items"][0], "00200");
    measure("连续搜索10次", || {
        for i in 0..10 {
            let key = format!("{i}9999");
            assert_eq!(ask(0, "", &key, 0)["items"], json!([key]));
        }
    });
    assert_eq!(measure("切年", || ask(202601, "", "", 0))["total"], 100000);
    assert_eq!(
        measure("切科目", || ask(202601, "1122", "", 0))["total"],
        50000
    );
    measure("并排", || {
        std::thread::scope(|scope| {
            let second = scope.spawn(|| {
                let mut other = crate::workspace::Session::default();
                other.db = Some(
                    Connection::open_with_flags(&file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                        .unwrap(),
                );
                other
                    .act(
                        "auxDirectory",
                        json!({"q":{"page":"辅助明细","to":202512,"code":"1123"},"dim":"客户"}),
                        &desk,
                    )
                    .unwrap()
            });
            assert_eq!(ask(202601, "1123", "", 0)["items"][0], "00001");
            assert_eq!(second.join().unwrap()["total"], 50000);
        })
    });
}
