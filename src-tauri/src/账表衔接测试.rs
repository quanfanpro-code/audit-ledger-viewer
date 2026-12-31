use super::*;
use serde_json::json;

#[test]
fn 级次混合与旧模板升级() {
    let mut c = fresh();
    let input = || {
        vec![sheet("余额","期间,科目编码,科目级次,客户,期初余额,借方发生额,贷方发生额,期末余额\n202601,1122,1,,0,10,0,10\n202601,1122,,,0,4,0,4\n202601,1122,,,0,6,0,6")]
    };
    let b = Batch::new(&c, input()).unwrap();
    let card = &b.cards[0];
    let mut t: Value = serde_json::from_str(&importer::mapping::template(card).unwrap()).unwrap();
    t[1]["科目级次"] = json!("");
    t[2] = json!(1);
    c.execute(
        "INSERT INTO templates VALUES(?,?)",
        rusqlite::params![card.sig, t.to_string()],
    )
    .unwrap();
    let b = preview(&mut c, input());
    assert_eq!(b.cards[0].fields[2], "科目级次");
    assert_eq!(b.cards[0].aux_groups[0].lines, [3, 4]);
    b.commit(&mut c, "更新").unwrap();
    assert_eq!(scalar(&c, "select count(*) from entries where k='H'"), 2);
    let x = db::balance::aux_children(&c, "1122", 202601, 202601, "").unwrap();
    assert_eq!(x["unassigned"]["pending"], false, "{x}");
}
#[test]
fn 展开按完整路径紧跟上级并保留手动排序() {
    let mut c = fresh();
    save(&mut c, vec![sheet(
        "余额",
        "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额
202601,4000,甲,0,12,0,12
202601,7000,乙,0,8,0,8
202601,3000,子,0,12,0,12
202601,6000,孙,0,12,0,12",
    )]);
    c.execute(
        "UPDATE entries SET row_role='科目汇总',
         parent_code=CASE code WHEN '3000' THEN '4000' WHEN '6000' THEN '3000' ELSE '' END,
         parent_state=CASE WHEN code IN ('3000','6000') THEN '有上级' ELSE '根' END,
         extra=CASE code WHEN '3000' THEN '2' WHEN '6000' THEN '3' ELSE '1' END WHERE k='B'",
        [],
    ).unwrap();
    let mut q = Query {
        page: "余额".into(),
        balance_mode: "原表".into(),
        from: 202601,
        to: 202601,
        level: 1,
        ..Default::default()
    };
    let codes = |q: &Query| {
        db::balance::view(&c, q).unwrap().rows.into_iter().map(|r| r[0].clone()).collect::<Vec<_>>()
    };
    assert_eq!(codes(&q), ["4000", "7000"]);
    q.expand.push("4000".into());
    assert_eq!(codes(&q), ["4000", "3000", "7000"]);
    q.expand.push("3000".into());
    assert_eq!(codes(&q), ["4000", "3000", "6000", "7000"]);
    q.sort = vec![(0, true)];
    assert_eq!(codes(&q), ["7000", "6000", "4000", "3000"]);
}
#[test]
fn 原生表级次无区分() {
    for level in ["", "1"] {
        let mut c = fresh();
        save(&mut c,vec![sheet("余额",&format!("期间,科目编码,科目级次,客户,期末余额\n202601,1122,{level},,10\n202601,1122,{level},甲,10"))]);
        assert_eq!(scalar(&c, "select count(*) from entries where k='H'"), 1);
    }
}
#[test]
fn 成对维度优先且主体隔离() {
    let mut c = fresh();
    let b = Batch::new(
        &c,
        vec![sheet(
            "表",
            "关联公司编码,关联公司名称,项目状态编码,项目状态名称,合同日期·编码,合同日期·名称",
        )],
    )
    .unwrap();
    for (pair, k) in b.cards[0]
        .fields
        .chunks(2)
        .zip(["关联公司", "项目状态", "合同日期"])
    {
        assert_eq!(pair, vec![format!("维度:{k}"); 2]);
    }
    let mut b = Batch::new(
        &c,
        vec![
            sheet(
                "2026年_甲_科目余额表.xlsx",
                "期间,科目编码,期末余额\n202601,1,10",
            ),
            sheet(
                "2026年_乙_科目余额表.xlsx",
                "期间,科目编码,期末余额\n202601,2,10",
            ),
        ],
    )
    .unwrap();
    assert!(b.preview(&mut c).is_err());
}
#[test]
fn 未挂维度和全空分别联查() {
    let mut c = fresh();
    save(&mut c,vec![sheet("序时账","期间,凭证号,科目编码,借方金额,贷方金额,部门,客户\n202601,1,1122,1,0,,\n202601,1,1122,2,0,甲,\n202601,1,1122,4,0,,乙\n202601,1,1001,0,7,,")]);
    for (key, n) in [("", 7), ("*", 1), ("客户", 3), ("部门", 5)] {
        let q: Query =
            serde_json::from_value(json!({"page":"序时账","code":"1122","missingDim":key}))
                .unwrap();
        assert_eq!(query(&c, &q).unwrap().dr, n * 10000);
    }
}
#[test]
fn 最完整组合与并列() {
    let mut i = db::balance::AuxIndex::default();
    for k in ["部门:甲", "部门:甲；业务项目:乙"] {
        i.insert(2026, "1", k);
    }
    let ds = "部门:甲；业务项目:乙；客户:丙";
    assert_eq!(
        i.resolve(2026, "1", ds, |_| true),
        Some("部门:甲；业务项目:乙")
    );
    i.insert(2026, "1", "部门:甲；客户:丙");
    assert_eq!(i.resolve(2026, "1", ds, |_| true), None);
}
#[test]
fn 上游成品() {
    let Some(dir) = std::env::var_os("LEDGER_HANDOFF") else {
        return;
    };
    let mut c = fresh();
    let mut input = vec![];
    for path in fs::read_dir(dir).unwrap() {
        input.extend(read(&path.unwrap().path()).unwrap());
    }
    assert_eq!(input.len(), 2);
    let b = preview(&mut c, input);
    let original = b.sheets.iter().find(|s| s.sheet == "余额表").unwrap();
    assert_eq!(original.trace.len(), 2);
    assert_eq!(original.trace[1][2], "部门");
    assert_eq!(
        original.handoff.as_ref().unwrap().choices["112201"].0,
        "客户"
    );
    assert_eq!(b.org, "示例主体");
    assert_eq!(b.book, "总账");
    b.commit(&mut c, "更新").unwrap();
    assert_eq!(scalar(&c, "SELECT count(*) FROM entries WHERE k='H'"), 2);
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM entries WHERE k='J' AND top_code='1122' AND top_name='应收账款'"
        ),
        2
    );
    let id = scalar(&c, "select src from entries where k='H' limit 1");
    let stored = importer::raw(&c, id).unwrap().0;
    assert_eq!(stored.trace[1][11], "8");
    assert_eq!(
        scalar(
            &c,
            "select count(*) from entries where code='112201' and k='J' and main='' and dims<>''"
        ),
        1
    );
    let x = db::balance::aux_children(&c, "112201", 202601, 202601, "").unwrap();
    assert_eq!(x["dimBy"], "客户");
    assert_eq!(x["unassigned"]["dr"], "6.00", "{x}");
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM entries WHERE code='112201' AND main='待核'"
        ),
        0
    );
}

#[test]
fn 本机分组核验() {
    let Some(file) = std::env::var_os("LEDGER_BATCH") else {
        return;
    };
    let batches: Vec<Vec<PathBuf>> = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    let load = |files: &[PathBuf]| {
        files
            .iter()
            .flat_map(|p| read(p).unwrap())
            .collect::<Vec<_>>()
    };
    let mut c = fresh();
    let mut mixed = Batch::new(&c, load(&[batches[0][0].clone(), batches[1][0].clone()])).unwrap();
    assert!(mixed
        .preview(&mut c)
        .unwrap_err()
        .to_string()
        .contains("单体"));
    std::thread::scope(|s| {
        for (i, files) in batches.iter().enumerate() {
            s.spawn(move||{
 println!("开始组{i}");
 let file=std::env::temp_dir().join(path("auditbook").file_name().unwrap());
 let mut c=db::open(&file).unwrap();
 let input=load(files);
 assert_eq!(input.len(),if i==3{4}else{2});
 let b=preview(&mut c,input);
 println!("完成预览组{i}");
 println!("组{i}主维度待核 {}",scalar(&c,"SELECT count(*) FROM stage WHERE main='待核'"));
 let mut ps=b.cards.iter().filter(|k|k.kind=="B").map(|k|k.period.clone()).collect::<Vec<_>>();
 ps.sort();
 assert_eq!(ps,[vec!["202611"],vec!["202610"],vec!["202611"],vec!["202512","202612"]][i]);
 b.commit(&mut c,"更新").unwrap();
 let n=|k|scalar(&c,&format!("select count(*) from entries where k='{k}'"));
 println!("组{i} {ps:?} 主{} 辅{} 逐笔{} {:?}",n("B"),n("H"),n("J"),sets(&c,"SELECT item,status,count(*) FROM issues GROUP BY item,status").unwrap());
 if i<2 {assert_eq!((n("B"),n("H")),[(549,5097),(83,906)][i]);}
 let unbalanced=scalar(&c,"WITH h AS (select rawp,firstp,code,sum(opening) o,sum(dr) d,sum(cr) t,sum(closing) x from entries where k='H' group by rawp,firstp,code) select count(*) from h join entries b using(rawp,firstp,code) where b.k='B' and (b.opening is not h.o or b.dr is not h.d or b.cr is not h.t or b.closing is not h.x)");
 assert_eq!(unbalanced,0);
 if i==1{assert_eq!(scalar(&c,"select count(*) from entries where k='H' and code='1801' and line between 400 and 402"),3);}
 if i==2{assert_eq!(scalar(&c,"select count(*) from entries where k='H' and dims like '%未列明辅助项目%'"),6);}
 for p in ps{
 let to=p.parse::<i64>().unwrap();let year=to/100;let from=year*100+1;
 let a=json!({"from":from,"to":to,"first":year,"last":year,"kind":1});
 let bal=query(&c,&Query{from,to,..q("余额")}).unwrap();
 assert!(bal.len()>0);
 assert_eq!(bal.meta["fullTotals"]["balanced"],true,"组{i}试算不平");
 assert!(query(&c,&Query{from,to,..q("体检")}).unwrap().len()>0);
 let r=reports::run(&mut c,&a).unwrap();
 println!("报表组{i} {to} 检查 {} 未映射 {} 提示数 {}",r["checks"],r["pending"].as_array().map_or(0,Vec::len),r["warnings"].as_array().map_or(0,Vec::len));
 assert!(!r["balance"].is_null()&&!r["income"].is_null());
 assert!(r["checks"].as_array().unwrap().iter().all(|x|x[6]=="0.00"),"{}",r["checks"]);
 assert_eq!(scalar(&c,"select count(*) from closing where why like '%待核%'"),0);
 assert!(!r["warnings"].as_array().unwrap().iter().any(|s|s.as_str().unwrap().contains("资产负债表不平")));
 assert!(!analysis::Suite::build(&mut c,&a).unwrap().sheets.is_empty());
 assert!(!monthly::read(&c,&a).unwrap().is_null());
 let empty=sets(&c,&format!("SELECT code,dr,cr FROM entries WHERE k='H' AND (dims='' OR dims='未拆分:未列明辅助项目') AND p={to} ORDER BY code")).unwrap();
 if i<=2{assert_eq!(empty.len(),6);}
 for row in empty{
 let code=&row[0];
 let x=db::balance::aux_children(&c,code,from,to,"").unwrap();
 assert_eq!(db::balance::catalog(&c,code).unwrap()[code]["hasAux"],true);
 let key=x["unassigned"]["missingDim"].as_str().unwrap_or("");
 let query_args:Query=serde_json::from_value(json!({"from":from,"to":to,"code":code,"exactCode":true,"page":"序时账","missingDim":key})).unwrap();
 let t=query(&c,&query_args).unwrap();
 let detail=query(&c,&Query{page:"明细".into(),..query_args}).unwrap();
 assert_eq!((t.len(),t.dr,t.cr),(detail.len(),detail.dr,detail.cr));
 println!("空分户 {code} {key} {} {} {} 差额{}",t.len(),t.dr,t.cr,x["diff"]);
 assert_ne!(key,"");
 assert_eq!(x["unassigned"]["pending"],false,"{}",x["diff"]);
 assert_eq!(importer::parse::amount(x["unassigned"]["dr"].as_str().unwrap()).unwrap().unwrap() as i128,t.dr);
 assert_eq!(importer::parse::amount(x["unassigned"]["cr"].as_str().unwrap()).unwrap().unwrap() as i128,t.cr);
 assert_eq!((t.dr,t.cr),(row[1].parse().unwrap(),row[2].parse().unwrap()));
 if let Some(n)=match code.as_str(){"1801.01.01"=>Some(1),"1801.02.01"=>Some(46),"1801.02.03"=>Some(27),"1801.02.99"=>Some(10),"630199"=>Some(5),"640302"|"640303"|"640304"=>Some(13),"640310"|"671199"=>Some(2),_=>None}{assert_eq!(t.len(),n);}
 }
 }
 });
        }
    });
}

#[test]
fn 空往来保留来源且不虚构客户() {
    let mut c = fresh();
    save(&mut c,vec![
 sheet("余额","期间,科目编码,科目名称,科目级次,客户名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,1122,应收账款,1,,0,0,30,-30\n202501,1122,应收账款,,甲,0,0,10,-10\n202501,1122,应收账款,,,0,0,20,-20"),
 sheet("序时账","日期,凭证号,科目编码,科目名称,借方,贷方,客户名称,部门名称\n20250101,1,1122,应收账款,,10,甲,\n20250101,1,1122,应收账款,,20,,乙\n20250101,1,1002,银行存款,30,,,")]);
    let a = json!({"from":202501,"to":202501,"reclass":true});
    let r = reports::run(&mut c, &a).unwrap();
    let row = r["detail"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["available"] == "20.00")
        .unwrap();
    assert_eq!(row["object"], "");
    assert_eq!(row["origin"][1], 4);
    assert_eq!(row["unassigned"], "客户");
    assert_eq!(row["pending"], true);
}
#[test]
fn 空辅助调整期及无编码全称() {
    let mut c = fresh();
    let mut input = vec![];
    for (p, op, d, x) in [
        (202512, 0, 10, 10),
        (202513, 10, 3, 13),
        (202601, 13, 0, 13),
    ] {
        let name = if p == 202601 {
            "服务 二组"
        } else {
            "服务 一组"
        };
        input.push(sheet("余额",&format!("期间,科目编码,科目名称,科目级次,客户编码,客户名称,期初余额,借方发生额,贷方发生额,期末余额\n{p},1122,应收账款,1,,,{op},0,0,{op}\n{p},1122,应收账款,,,,{op},{d},0,{x}\n{p},1122,应收账款,,,{name},0,0,{d},-{d}")));
    }
    let mut b = Batch::new(&c, input).unwrap();
    b.cards[0].cover = "12".into();
    b.preview(&mut c).unwrap();
    b.commit(&mut c, "更新").unwrap();
    let keys = sets(
        &c,
        "SELECT json_extract(evidence,'$.object') FROM issues WHERE item='辅助跨年衔接'",
    )
    .unwrap();
    assert!(keys.iter().any(|r| r[0].contains("服务 一组")), "{keys:?}");
    assert_eq!(scalar(&c,"SELECT count(*) FROM issues WHERE item='辅助跨年衔接' AND json_extract(evidence,'$.object')='' AND status='有差异'"),0);
}
#[test]
fn 空分户与非空分户同额不得剔除() {
    let mut c = fresh();
    save(&mut c,vec![sheet("余额","期间,科目编码,科目级次,客户,期初余额,借方发生额,贷方发生额,期末余额\n202601,1122,1,,0,20,0,20\n202601,1122,,甲,0,10,0,10\n202601,1122,,,0,10,0,10")]);
    assert_eq!(
        scalar(
            &c,
            "select count(*) from issues where item='辅助余额核对' and status='已相符'"
        ),
        1
    );
}

#[test]
fn 旧成品优先业务分户并保留其他维度() {
    let mut c = fresh();
    save(&mut c,vec![
 sheet("余额","期间,科目编码,科目级次,辅助核算编码,辅助核算名称,部门编码,部门名称,借方发生额,期末余额\n202601,6603,1,,,,,12,12\n202601,6603,,,,,甲,10,10\n202601,6603,,,,,,2,2"),
 sheet("序时账","期间,科目编码,凭证号,辅助核算编码,辅助核算名称,部门编码,部门名称,主表项目编码,主表项目名称,借方金额,贷方金额\n202601,6603,1,,收款,,甲,,收款,10,0\n202601,6603,1,,收款,,,,收款,2,0\n202601,1001,1,,,,,,,0,12")]);
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM entries WHERE k='J' AND code='6603' AND main='甲'"
        ),
        1
    );
    assert_eq!(scalar(&c,"SELECT count(*) FROM entries WHERE k='J' AND code='6603' AND main='' AND dims='主表项目:收款'"),1);
    db::put(&c, "rule:6603", "主表项目").unwrap();
    importer::dimensions(&c, "entries").unwrap();
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM entries WHERE k='J' AND code='6603' AND main='收款'"
        ),
        2
    );
}
#[test]
fn 交接元信息有误时拒绝降级导入() {
    let mut w = rust_xlsxwriter::Workbook::new();
    for name in ["余额表", "账表说明"] {
        let s = w.add_worksheet();
        s.set_name(name).unwrap().write(0, 0, "错列").unwrap();
        if name == "账表说明" {
            s.set_hidden(true);
        }
    }
    let p = path("xlsx");
    w.save(&p).unwrap();
    assert!(read(&p).is_err());
}

#[test]
fn 损益分户不受现金流附加维度干扰() {
    let mut c = fresh();
    save(&mut c,vec![sheet("序时账","期间,凭证号,科目编码,科目名称,借方金额,贷方金额,部门名称,主表项目编码,主表项目名称\n202601,1,6602,管理费用,10,0,甲,01,支付\n202601,1,1002,银行存款,0,10,,,\n202601,2,6602,管理费用,0,10,甲,,\n202601,2,4103,本年利润,10,0,,,")]);
    assert_eq!(
        scalar(
            &c,
            "select count(*) from closing where why='期间损益结转核平'"
        ),
        2
    );
    assert_eq!(
        scalar(
            &c,
            "select count(*) from entries where dims like '%主表项目:%'"
        ),
        1
    );
}

#[test]
fn 同科目单列空缺不得推翻已匹配的主辅助() {
    let mut c = fresh();
    save(&mut c,vec![sheet("余额","期间,科目编码,科目级次,辅助核算编码,辅助核算名称,部门编码,部门名称,业务项目编码,业务项目名称,期末余额\n202601,5101,1,,,,,,,12\n202601,5101,,,项目甲,,,,项目甲,10\n202601,5101,,,,,部门乙,,,2")]);
    assert_eq!(
        scalar(
            &c,
            "select count(*) from entries where k='H' and dims='部门:部门乙' and main=''"
        ),
        1
    );
    assert_eq!(
        db::balance::catalog(&c, "5101").unwrap()["5101"]["auto"],
        "业务项目"
    );
}

#[test]
fn 仅缺主行的科目按已证实明细汇总() {
    let mut c = fresh();
    let b=preview(&mut c,vec![sheet("余额","期间,科目编码,科目级次,客户,期初余额,借方发生额,贷方发生额,期末余额\n202601,1001,1,,0,0,12,-12\n202601,1122,,甲,0,10,0,10\n202601,1122,,,0,2,0,2")]);
    let x = b.summary["totals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x[0] == "B")
        .unwrap();
    assert_eq!(x[3], "12.0000");
    b.commit(&mut c, "更新").unwrap();
    assert_eq!(scalar(&c, "select count(*) from entries where k='H'"), 2);
    for request in [
        serde_json::json!({"page":"余额"}),
        serde_json::json!({"page":"余额","balanceMode":"原表"}),
    ] {
        let t = query(&c, &serde_json::from_value(request).unwrap()).unwrap();
        assert_eq!(t.rows.len(), 1);
        assert_eq!(t.rows[0][0], "1001");
        assert_eq!(t.meta["fullTotals"]["dr"], "0.00");
        assert_eq!(t.meta["filteredTotals"]["cr"], "12.00");
        assert_eq!(t.meta["fullTotals"]["balanced"], false);
    }
    let t = query(
        &c,
        &Query {
            balance_mode: "辅助汇总".into(),
            ..q("余额")
        },
    )
    .unwrap();
    assert_eq!(t.rows.len(), 2);
    assert!(t.rows[1][13].contains("辅助明细汇总"));
    assert_eq!(t.meta["fullTotals"]["balanced"], true);
}
#[test]
fn 辅助明细只查全部空不依赖余额表() {
    let mut c = fresh();
    save(&mut c, vec![journal(202601, 10)]);
    let t = query(
        &c,
        &Query {
            missing_dim: "原始组合".into(),
            ..q("辅助明细")
        },
    )
    .unwrap();
    assert_eq!((t.len(), t.cr), (1, 100000));
}

#[test]
fn 旧占位的空分户只计一次() {
    let mut c = fresh();
    save(&mut c,vec![
 sheet("余额","期间,科目编码,科目级次,辅助核算编码,辅助核算名称,部门编码,部门名称,期初余额,借方发生额,贷方发生额,期末余额\n202601,6603,1,,,,,0,12,0,12\n202601,6603,,,甲,,甲,0,10,0,10\n202601,6603,,,未列明辅助项目,,,0,2,0,2"),
 sheet("序时账","期间,科目编码,凭证号,辅助核算编码,辅助核算名称,部门编码,部门名称,借方金额,贷方金额\n202601,6603,1,,甲,,甲,10,0\n202601,6603,1,,,,,2,0\n202601,1001,1,,,,,0,12")]);
    let x = db::balance::aux_children(&c, "6603", 202601, 202601, "").unwrap();
    assert_eq!(x["unassigned"]["pending"], false, "{x}");
    assert_eq!(x["unassigned"]["dr"], "2.00", "{x}");
}

#[test]
fn 空交接表不能绕过校验() {
    let mut w = rust_xlsxwriter::Workbook::new();
    w.add_worksheet()
        .set_name("余额表")
        .unwrap()
        .write(0, 0, "科目编码")
        .unwrap();
    w.add_worksheet()
        .set_name("账表说明")
        .unwrap()
        .set_hidden(true);
    let p = path("xlsx");
    w.save(&p).unwrap();
    assert!(read(&p).is_err());
}

#[test]
fn 月度发生只用分录且能查账表差异() {
    let mut c=fresh();
    save(&mut c,vec![
        sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202601,7001,示例,100,8,0,108\n202603,7001,示例,100,17,0,117"),
        sheet("序时账","日期,凭证号,科目编码,科目名称,借方,贷方\n20260101,1,7001,示例,8,0\n20260301,2,7001,示例,12,0\n20260312,3,7001,示例,-3,0")
    ]);
    for rolling in [false,true] {
        let month=monthly::read(&c,&json!({"from":202603,"to":202603,"code":"7001","runningBalance":rolling})).unwrap();
        let row=&month[0];
        assert_eq!(row[6],"9.00","{row}");
        assert_eq!(row[7],"0.00");
        assert!(row[11].as_str().unwrap().contains("待核"),"{row}");
        if rolling {
            assert_eq!(row[5],"108.00");
            assert_eq!(row[10],"117.00");
        }
    }
}
#[test]
fn 字母调整期与原表双边追溯() {
    let mut w=rust_xlsxwriter::Workbook::new();
    let s=w.add_worksheet();
    s.set_name("序时账").unwrap();
    let cols="日期 凭证类型 凭证号 摘要 科目编码 科目名称 借方金额 贷方金额 主辅助编码 主辅助名称 一级编码 一级科目 期间";
    for (col,v) in cols.split_whitespace().enumerate(){s.write(0,col as u16,v).unwrap();}
    for (i,code) in ["1002","2001"].iter().enumerate(){
        for (j,v) in ["2025-12-31","记","1","调整",*code,"示例",if i==0{"10"}else{"0"},if i==0{"0"}else{"10"},"","",*code,"示例","2025-AA"].iter().enumerate(){
            s.write(i as u32+1,j as u16,*v).unwrap();
        }
    }
    let s=w.add_worksheet();
    s.set_name("账表说明").unwrap().set_hidden(true);
    s.write_row(0,0,["区块","键","值","备注"]).unwrap();
    let keys="协议版本 来源工具 表类型 公司名称 公司编码 账簿名称 年度 起始期间 截止期间 发生额口径 含调整期 调整期范围 主辅判定 金额精度 主表工作表 原始辅助余额表 币种 生成批次";
    for (n,(k,v)) in keys.split_whitespace().zip(["2","ledger-cleaner","序时账","示例","","","2025","202501","2025AA","序时账逐笔","是","2025AA","逐笔分录","2","序时账","","人民币","样例"]).enumerate(){
        s.write_row(n as u32+1,0,["元信息",k,v,""]).unwrap();
    }
    s.write(1,2,2).unwrap().write(14,2,2).unwrap();
    for (n,k) in cols.split_whitespace().enumerate(){
        s.write_row(n as u32+19,0,["列角色",k,k]).unwrap();
        s.write(n as u32+19,3,(n+1) as i32).unwrap();
    }
    let p=path("xlsx");
    w.save(&p).unwrap();
    let mut c=fresh();
    let data=read(&p).unwrap();
    save(&mut c,data);
    assert_eq!(scalar(&c,"select count(*) from entries where k='J' and rawp='2025-AA'"),2);
}
#[test]
fn 原貌_零净额双边不隐藏且合计保留原方向(){
    let mut c=fresh();
    save(&mut c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额
202601,7001,示例,0,0,0,0
202601,7002,示例,-5,0,0,-5")]);
    c.execute("update entries set original_sides=case code when '7001' then '[400000,400000,0,0,400000,400000]' else '[-50000,0,0,0,-50000,0]' end where k='B'",[]).unwrap();
    let q=db::query::Query{page:"余额".into(),balance_mode:"原表".into(),hide_all_zero:true,level:1,from:202601,to:202601,..Default::default()};
    let t=db::balance::view(&c,&q).unwrap();
    assert_eq!(t.rows.len(),2,"{:?}",t.rows);
    assert_eq!(t.meta["filteredTotals"]["openingDr"],"35.00","{}",t.meta);
    assert_eq!(t.meta["filteredTotals"]["openingCr"],"40.00");
}

#[test]
fn 跨年核实_筛选按当年组合核对不补历史产品() {
    let mut c = fresh();
    let mut journal = String::from("日期,凭证号,科目编码,科目名称,借方,贷方,客户,项目");
    for year in [2024, 2025] {
        for m in 1..=12 {
            journal.push_str(&format!("
{year}{m:02}01,1,9001,其他,1,0,乙,"));
        }
    }
    journal.push_str("
20241101,2,1122,往来,6,0,甲,
20250201,3,1122,往来,0,3,甲,新");
    save(&mut c, vec![sheet("余额","期间,科目编码,科目名称,科目级次,客户,项目,期初余额,借方发生额,贷方发生额,期末余额
202412,1122,往来,1,,,9,6,0,15
202412,1122,往来,,甲,,9,6,0,15
202512,1122,往来,1,,,15,0,3,12
202512,1122,往来,,甲,,15,0,0,15
202512,1122,往来,,甲,新,0,0,3,-3"), sheet("序时账",&journal)]);
    c.execute("UPDATE entries SET firstp=p-11 WHERE k IN ('B','H')",[]).unwrap();
    let run = |q: Value| db::balance::party_cross_summary(&c,&q).unwrap();
    let q = json!({"party":"甲","from":202410,"to":202505});
    let v=run(q.clone());
    assert_eq!(v["flowComplete"],true,"{v}");
    assert_eq!(v["openingComplete"],true,"{v}");
    assert_eq!(v["openingDr"],"9.00");
    assert_eq!(v["dr"],"6.00");
    assert_eq!(v["cr"],"3.00");
    let sub=run(json!({"party":"甲","from":202410,"to":202505,"dimFilters":[["项目","新"]]}));
    assert_eq!(sub["openingComplete"],false,"{sub}");
    assert_eq!(sub["flowComplete"],false,"{sub}");
    c.execute("UPDATE entries SET dr=dr+10000 WHERE k='J' AND code='1122' AND p=202411",[]).unwrap();
    assert_eq!(run(q)["flowComplete"],false);
}

#[test]
fn 原貌_只取起止时点双边且保留同向负数() {
    let mut c=fresh();
    let balances=||sheet("余额","期间,科目编码,科目名称,科目级次,客户,期初余额,借方发生额,贷方发生额,期末余额
202512,1122,往来,1,,-2,0,0,-2
202512,1122,往来,,甲,-2,0,0,-2
202612,1122,往来,1,,-2,0,0,-2
202612,1122,往来,,甲,-2,0,0,-2");
    save(&mut c,vec![balances()]);
    c.execute("update entries set firstp=p-11,original_sides='[-20000,0,0,0,-20000,0]' where k='H'",[]).unwrap();
    let v=db::balance::party_cross_summary(&c,&json!({"party":"甲","from":202501,"to":202612})).unwrap();
    assert_eq!(v["openingDr"],"-2.00","{v}");
    assert_eq!(v["closingCr"],"0.00","{v}");
    let v=db::balance::party_cross_summary(&c,&json!({"party":"甲","from":202503,"to":202606})).unwrap();
    assert!(v["openingDr"].is_null() && v["closingCr"].is_null(),"{v}");
    let mut journal=String::from("日期,凭证号,科目编码,科目名称,借方,贷方,客户");
    for year in [2025,2026] {
        for m in 1..=12 {
            journal.push_str(&format!("\n{year}{m:02}01,2,9001,其他,1,0,乙"));
        }
    }
    let mut c=fresh();
    save(&mut c,vec![balances(),sheet("序时账",&journal)]);
    assert_eq!(scalar(&c,"select count(distinct p) from flows"),24);
    c.execute("update entries set firstp=p-11 where k='B'",[]).unwrap();
    c.execute("update entries set firstp=p-11,original_sides='[30000,50000,0,0,30000,50000]' where k='H'",[]).unwrap();
    assert!(sets(&c,"select evidence from issues where item='年初冲突' and code='1122'").unwrap().is_empty());
    let evidence = db::balance::build(&c,&Query{page:"跨科目汇总".into(),from:202503,to:202606,level:99,dim_filters:vec![("@party".into(),"甲".into())],..Default::default()},true).unwrap();
    assert_eq!(evidence.rows[0][5],"2.00","{:?}",evidence.rows);
    assert_eq!(evidence.rows[0][9],"2.00","{:?}",evidence.rows);
    let v=db::balance::party_cross_summary(&c,&json!({"party":"甲","from":202503,"to":202606})).unwrap();
    assert_eq!(v["closingDr"],"3.00","{v}");
    assert_eq!(v["openingCr"],"5.00","{v}");
    assert_eq!(v["flowComplete"],true,"{v}");
    assert_eq!(v["dr"],"0.00","{v}");
    assert_eq!(v["cr"],"0.00","{v}");
    c.execute("UPDATE flows SET p=202402 WHERE p=202505",[]).unwrap();
    c.execute("UPDATE entries SET p=202402 WHERE p=202505",[]).unwrap();
    let missing=db::balance::party_cross_summary(&c,&json!({"party":"甲","from":202503,"to":202606})).unwrap();
    assert_eq!(missing["flowComplete"],false);
    let table=query(&c,&Query{page:"辅助余额".into(),balance_mode:"辅助汇总".into(),from:202501,to:202612,..Default::default()}).unwrap();
    assert!(!table.row_meta.is_empty());
    for meta in table.row_meta.values() {
        assert!(meta.get("auxPeriodKeys").is_none_or(Value::is_array),"{meta}");
    }
}

#[test]
fn 原貌_只承接边界与原时点之间无发生的双边(){
    for (missing,offset) in [(false,false),(true,false),(false,true)] {
        let mut c=fresh();
        let mut entries=String::from("日期,凭证号,科目编码,科目名称,借方,贷方,客户");
        for i in 1..=6 {
            if !missing || i!=6 {
                entries.push_str(&format!("\n20250{i}09,2,9001,其他,1,0,乙"));
            }
        }
        entries.push_str("\n20250409,3,1122,往来,7,0,甲");
        if offset {
            entries.push_str("\n20250102,4,1122,往来,1,0,甲\n20250103,5,1122,往来,-1,0,甲");
        }
        save(&mut c,vec![sheet("余额","期间,科目编码,科目名称,科目级次,客户,期初余额,借方发生额,贷方发生额,期末余额
202506,1122,往来,1,,-2,7,0,5
202506,1122,往来,,甲,-2,7,0,5"),sheet("序时账",&entries)]);
        c.execute("update entries set firstp=202501,original_sides='[-20000,0,70000,0,80000,30000]' where k='H'",[]).unwrap();
        let run=|from,to| db::balance::party_cross_summary(&c,&json!({"party":"甲","from":from,"to":to})).unwrap();
        let v=run(202502,202505);
        assert_eq!(v["openingDr"],if offset {Value::Null} else {json!("-2.00")},"{v}");
        assert_eq!(v["closingCr"],if missing {Value::Null} else {json!("3.00")},"{v}");
        if !missing && !offset {
            assert_eq!(run(202502,202503)["closingDr"],"-2.00");
            assert_eq!(run(202505,202505)["openingDr"],"8.00");
        }
    }
}

#[test]
fn 原貌_明确占位不归给未设置该列的对象(){
    let mut index = db::balance::AuxIndex::default();
    index.insert(2026, "9", "部门:甲");
    let marker=importer::dims::missing("分类",Some(&[String::new(),"~".into()]));
    let marked=format!("部门:甲；{marker}");
    assert_eq!(index.resolve(2026, "9", &marked, |_|true),None);
    index.insert(2026, "9", &marked);
    assert_eq!(index.resolve(2026, "9", &marked, |_|true),Some(marked.as_str()));
    let blank=format!("部门:甲；{}",importer::dims::missing("分类",None));
    assert_eq!(index.resolve(2026, "9", &blank, |_|true),None);
}

#[test]
fn 原貌_未标注辅助与占位值联查(){
    let mut w=rust_xlsxwriter::Workbook::new();
    let s=w.add_worksheet();
    s.set_name("序时账").unwrap();
    let cols="日期 凭证类型 凭证号 摘要 科目编码 科目名称 借方金额 贷方金额 主辅助编码 主辅助名称 一级编码 一级科目 期间 未标注辅助1编码 未标注辅助1名称 未标注辅助2编码 未标注辅助2名称";
    s.write_row(0,0,cols.split_whitespace()).unwrap();
    for i in 1..=2{
        s.write_row(i,0,["2025-02-03","记","1","业务","5001","试算","10","0","","甲","5001","试算","202502","","甲"]).unwrap();
    }
    let s=w.add_worksheet();
    s.set_name("账表说明").unwrap().set_hidden(true);
    s.write_row(0,0,["区块","键","值","备注"]).unwrap();
    let keys="协议版本 来源工具 表类型 公司名称 公司编码 账簿名称 年度 起始期间 截止期间 发生额口径 含调整期 调整期范围 主辅判定 金额精度 主表工作表 原始辅助余额表 币种 生成批次";
    for (n,(k,v)) in keys.split_whitespace().zip(["2","ledger-cleaner","序时账","示例","","","2025","202501","202512","序时账逐笔","否","","逐笔分录","2","序时账","","人民币","样例"]).enumerate(){
        s.write_row(n as u32+1,0,["元信息",k,v,""]).unwrap();
    }
    s.write(1,2,2).unwrap().write(14,2,2).unwrap();
    for (n,k) in cols.split_whitespace().enumerate(){
        let role=match n{13=>"维度编码:未标注辅助1",14=>"维度名称:未标注辅助1",15=>"维度编码:未标注辅助2",16=>"维度名称:未标注辅助2",_=>k};
        s.write_row(n as u32+19,0,["列角色",k,role]).unwrap();
        s.write(n as u32+19,3,(n+1) as i32).unwrap();
    }
    s.write_row(36,0,["辅助原貌","2","5001",r#"{"对应":{"未标注辅助1":"项目"}}"#]).unwrap();
    s.write_row(37,0,["辅助原貌","3","5001",r#"{"对应":{"未标注辅助1":"项目","未标注辅助2":"分类"},"占位":{"未标注辅助2":["","~"]}}"#]).unwrap();
    let p=path("xlsx");
    w.save(&p).unwrap();
    let mut c=fresh();
    save(&mut c,read(&p).unwrap());
    assert_eq!(scalar(&c,"select count(*) from entries where dims='项目:甲'"),1);
    assert_eq!(scalar(&c,"select count(distinct dims) from entries where k='J'"),2);
    assert_eq!(scalar(&c,"select count(*) from entries where main='甲'"),2);
    let marker=importer::dims::missing("分类",Some(&[String::new(),"~".into()]));
    assert_eq!(c.query_row("select count(*) from entries where dims=?",[format!("项目:甲；{marker}")],|r|r.get::<_,i64>(0)).unwrap(),1);
    w.worksheet_from_name("账表说明").unwrap().write(37,3,r#"{"对应":{"未标注辅助1":"项目","未标注辅助2":"分类"}}"#).unwrap();
    let no_mark_file=path("xlsx");
    w.save(&no_mark_file).unwrap();
    let no_mark=read(&no_mark_file).unwrap();
    let mut other=fresh();
    let mut invalid=Batch::new(&other,no_mark).unwrap();
    assert!(invalid.preview(&mut other).is_err());
    w.worksheet_from_name("账表说明").unwrap().write(37,2,"5002").unwrap();
    let broken=path("xlsx");
    w.save(&broken).unwrap();
    assert!(read(&broken).is_err());
}

#[test]
fn 原表净额为零仍能查双边(){
    let mut c=fresh();
    save(&mut c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202601,7001,示例,0,10,0,10")]);
    c.execute("update entries set original_sides='[400000,400000,100000,0,500000,400000]' where k='B'",[]).unwrap();
    let q=db::query::Query{page:"余额".into(),balance_mode:"原表".into(),level:1,from:202601,to:202601,..Default::default()};
    let t=db::balance::view(&c,&q).unwrap();
    assert_eq!(t.row_meta[&json!(["7001",""]).to_string()]["originalSides"],json!(["40.00","40.00","10.00","0.00","50.00","40.00"]));
}
#[test]
fn 交接表校验主体与调整范围() {
    let Some(dir) = std::env::var_os("LEDGER_HANDOFF") else {
        return;
    };
    let mut c = fresh();
    let mut s = read(&PathBuf::from(dir).join("序时账.xlsx"))
        .unwrap()
        .pop()
        .unwrap();
    s.file = "2026年_示例主体_序时账.xlsx".into();
    let meta = &mut s.handoff.as_mut().unwrap().meta;
    meta.insert("公司名称".into(), String::new());
    meta.insert("含调整期".into(), "是".into());
    meta.insert("调整期范围".into(), "202614".into());
    meta.insert("截止期间".into(), "202614".into());
    s.rows[1][12] = "202613".into();
    let mut b = Batch::new(&c, vec![s]).unwrap();
    assert_eq!(b.cards[0].org, "示例主体");
    assert!(b.preview(&mut c).is_err());
}
