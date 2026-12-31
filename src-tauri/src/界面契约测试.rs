#![allow(non_snake_case)]
use crate::{
    db::{
        self,
        query::{query, Query},
    },
    workspace::Session,
};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::sync::atomic::AtomicU64;
fn book() -> Connection {
    static ID: AtomicU64 = AtomicU64::new(0);
    let p = format!(
        "target/契约-{}-{}-{}.auditbook",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
        ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    db::open(p.as_ref()).unwrap()
}
#[test]
fn 原账170_原表分页搜索含非统计行及未舍入原文() {
    let mut c = book();
    let sheet = crate::importer::read::Sheet {
        file: "样本.csv".into(),
        sheet: "原表".into(),
        rows: [
            "日期,凭证号,科目编码,借方金额,贷方金额,状态",
            "2026-03-01,记1,1002,1.123456,,正常",
            "2026-03-02,记2,1002,100,,作废",
        ]
        .iter()
        .map(|s| s.split(',').map(str::to_string).collect())
        .collect(),
        ..Default::default()
    };
    let mut batch = crate::importer::Batch::new(&c, vec![sheet]).unwrap();
    batch.preview(&mut c).unwrap();
    batch.commit(&mut c, "更新").unwrap();
    let mut s = Session::default();
    s.db = Some(c);
    let data = ask(
        &mut s,
        "originalRows",
        json!({"id":1,"search":"记","offset":0}),
    );
    assert_eq!(data["count"], 2);
    assert_eq!(data["rows"][0][1][3], "1.123456");
    assert_eq!(data["rows"][1][0], 3);
    let only = ask(&mut s, "originalRows", json!({"id":1,"search":"作废"}));
    assert_eq!(only["count"], 1);
}

#[test]
fn 原账170_差额核实与刷新失败均不改原账复制及导出() {
    let mut c = book();
    let make = |file: &str, raw: &str| crate::importer::read::Sheet {
        file: file.into(),
        sheet: "表".into(),
        rows: raw
            .lines()
            .map(|r| r.split(',').map(str::to_string).collect())
            .collect(),
        ..Default::default()
    };
    let mut b=crate::importer::Batch::new(&c,vec![
       make("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202610,1002,银行存款,0,8,0,8\n202610,4001,实收资本,0,0,8,-8"),
       make("序时","日期,凭证号,科目编码,借方,贷方\n2026-10-09,1,1002,10,0\n2026-10-09,1,4001,0,10")
    ]).unwrap();
    b.preview(&mut c).unwrap();
    b.commit(&mut c, "更新").unwrap();
    let read = |c: &Connection| {
        let t = q(
            c,
            json!({"page":"余额","balanceMode":"原表","from":202610,"to":202610,"level":99}),
        );
        assert_eq!(t.rows[0][6], "8.00");
        let rows = t.rows.clone();
        let s = crate::exporter::Selection::new(c, std::sync::Arc::new(t), &[], "整表").unwrap();
        let mut w = Xlsx::new(Cursor::new(s.render(c, false, |_| Ok(())).unwrap())).unwrap();
        (
            rows,
            s.copy(c, 0).unwrap(),
            w.worksheet_range_at(0).unwrap().unwrap(),
        )
    };
    let before = read(&c);
    let rows = db::audit::sets(
        &c,
        "SELECT group_key FROM issues WHERE item='账表发生核对' AND status='有差异'",
    )
    .unwrap();
    assert_eq!(rows.len(), 2);
    assert!(
        db::audit::overview(&c).unwrap()["pending"]
            .as_u64()
            .unwrap()
            >= 2
    );
    assert_eq!(read(&c), before);
    let mut page = db::query::audit_page(&c, &json!({"auditItem":"账表发生核对"})).unwrap();
    let group = page["rows"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|g| g["groupKey"] == rows[0][0])
        .unwrap();
    db::audit::acknowledge(
        &mut c,
        &json!({"items":[group],"note":"原表与凭证差额"}),
        false,
    )
    .unwrap();
    assert_eq!(read(&c), before);
    c.execute_batch("CREATE TRIGGER fail_check BEFORE INSERT ON issues BEGIN SELECT RAISE(ABORT,'体检测试'); END;").unwrap();
    db::audit::refresh_optional(&c, &[202610].into()).unwrap();
    db::audit::try_again(&c).unwrap();
    let stale = db::audit::overview(&c).unwrap();
    assert!(!stale["retryMessage"].as_str().unwrap().is_empty());
    assert_eq!(stale["sources"].as_array().unwrap().len(), 2);
    assert_eq!(read(&c), before);
    c.execute_batch("DROP TRIGGER fail_check").unwrap();
    db::audit::try_again(&c).unwrap();
    assert_eq!(db::audit::overview(&c).unwrap()["retryMessage"], "");
    assert_eq!(read(&c), before);
}

#[test]
fn 原账170_辅助目录切换原表和主辅来源不复用其他口径() {
    let c = sample();
    c.execute_batch(
        "INSERT INTO entries(k,p,firstp,rawp,code,dims,src,line,opening,closing)
        VALUES('H',202602,202601,'202602','1122','客户:二月',1,4,0,0),
              ('H',202603,202601,'202603','1122','客户:三月',1,5,0,0);",
    )
    .unwrap();
    let mut s = session(c);
    let mut list = |page: &str, key: &str, source: &str| {
        ask(&mut s,"auxDirectory",json!({"q":{"page":page,"balanceMode":"原表","balanceRangeKey":key,"auxSource":source},"dim":"客户"}))["items"].clone()
    };
    assert_eq!(list("辅助余额", "202601:202602", ""), json!(["二月"]));
    assert_eq!(list("辅助余额", "202601:202603", ""), json!(["三月"]));
    assert_eq!(list("辅助明细", "", "主账").as_array().unwrap().len(), 2);
    assert_eq!(list("辅助明细", "", "辅助账"), json!([]));
}

fn sample() -> Connection {
    let c = book();
    c.execute_batch("INSERT INTO sources(id,file,sheet) VALUES(1,'原账','表');
INSERT INTO entries(k,p,rawp,day,word,no,v,code,name,memo,dr,dims,main,party,qty,unit,price,fx,src,line,extra)
VALUES ('J',202601,'202601','2026-01-02','记','2','v2','1122','应收账款','收',1000000,'客户:甲；项目:A','甲','甲','','','','',1,1,''),
('J',202601,'202601','2026-01-02','记','1','v1','1122','应收账款','冲',-1000000,'客户:乙','乙','乙','','','','',1,2,''),
('J',202601,'202601','2026-01-03','记','0','v0','1122','应收账款','余',1,'','','','','','','',1,3,''); INSERT INTO flows SELECT * FROM monthly;").unwrap();
    db::put(&c, db::balance::OPTION, "1").unwrap();
    c
}
fn ask(s: &mut Session, op: &str, a: Value) -> Value {
    s.act(op, a, &crate::workspace::Desk::default()).unwrap()
}
fn q(c: &Connection, v: Value) -> db::query::Table {
    query(c, &serde_json::from_value::<Query>(v).unwrap()).unwrap()
}

#[test]
fn 多年合并保留最新年两表顺序并在原位置插入往年独有项目() {
    fn names(rows: &Value) -> Vec<&str> {
        rows.as_array()
            .unwrap()
            .iter()
            .map(|r| r[0].as_str().unwrap())
            .collect()
    }
    let mut c = income();
    db::put(&c, "制度:2024", "银行·新准则").unwrap();
    let v = crate::reports::reports_multi_year(
        &mut c,
        &json!({"years":[2025,2024],"fromMonth":1,"toMonth":1}),
    )
    .unwrap();
    let ascending = crate::reports::reports_multi_year(
        &mut c,
        &json!({"years":[2024,2025],"fromMonth":1,"toMonth":1}),
    )
    .unwrap();
    assert_eq!(v["columns"][0]["year"], 2025);
    for (key, anchors, extra) in [
        (
            "balance",
            ["货币资金", "应收账款", "资产合计"],
            "发放贷款和垫款",
        ),
        ("income", ["营业收入", "营业成本", "净利润"], "利息收入"),
    ] {
        let merged = names(&v[key]);
        assert_eq!(merged, names(&ascending[key]));
        let latest = names(&v["columns"][0][key]);
        let old = names(&v["columns"][1][key]);
        let pos = |x: &str| merged.iter().position(|&n| n == x).unwrap();
        assert!(
            pos(anchors[0]) < pos(anchors[1]) && pos(anchors[1]) < pos(anchors[2]),
            "{key} {merged:?}"
        );
        assert_eq!(
            merged
                .iter()
                .copied()
                .filter(|x| latest.contains(x))
                .collect::<Vec<_>>(),
            latest
        );
        assert!(old.contains(&extra) && !latest.contains(&extra));
        assert_eq!(
            merged
                .iter()
                .copied()
                .filter(|x| !latest.contains(x))
                .collect::<Vec<_>>(),
            old.iter()
                .copied()
                .filter(|x| !latest.contains(x))
                .collect::<Vec<_>>()
        );
        assert!(pos(extra) < pos(anchors[2]));
        let before = old
            .iter()
            .take_while(|&&x| x != extra)
            .filter(|x| latest.contains(x))
            .last()
            .unwrap();
        let after = old
            .iter()
            .skip_while(|&&x| x != extra)
            .find(|x| latest.contains(x))
            .unwrap();
        assert!(pos(before) < pos(extra) && pos(extra) < pos(after));
        for (i, col) in v["columns"].as_array().unwrap().iter().enumerate() {
            for row in col[key].as_array().unwrap() {
                assert_eq!(
                    &v[key][pos(row[0].as_str().unwrap())][i + 1],
                    row.as_array().unwrap().last().unwrap()
                );
            }
        }
    }
}

fn 全零周转和静止科目() -> Connection {
    let c = book();
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price) VALUES
    ('B',202601,'202601',202601,202601,'1001','全零','',0,0,0,0,1,1,'','',''),
    ('B',202601,'202601',202601,202601,'6001','期末清零','',0,1000000,1000000,0,1,2,'','',''),
    ('B',202601,'202601',202601,202601,'1122','静止余额','',500000,0,0,500000,1,3,'','','')").unwrap();
    c
}
#[test]
fn 安全隐藏仅去全零并保留期末清零和静止科目() {
    let c = 全零周转和静止科目();
    let codes = |v: Value| {
        q(&c, v)
            .rows
            .into_iter()
            .map(|r| r[0].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        codes(json!({"page":"余额","hideAllZero":true})),
        ["1122", "6001"]
    );
    assert_eq!(
        codes(json!({"page":"余额","hide_all_zero":true})),
        ["1122", "6001"]
    );
    assert_eq!(codes(json!({"page":"余额","zero":true})), ["1122"]);
    assert_eq!(codes(json!({"page":"余额","idle":true})), ["6001"]);
    assert_eq!(
        codes(json!({"page":"余额","hideAllZero":false})),
        ["1001", "1122", "6001"]
    );
    c.execute_batch("UPDATE entries SET dr=NULL,cr=NULL WHERE code='1001'")
        .unwrap();
    assert_eq!(
        codes(json!({"page":"余额","hideAllZero":true})),
        ["1001", "1122", "6001"]
    );
}
#[test]
fn 整表导出重置安全隐藏() {
    let mut s = session(全零周转和静止科目());
    let v = ask(
        &mut s,
        "query",
        json!({"q":{"page":"余额","hideAllZero":true}}),
    );
    assert_eq!(v["count"], 2);
    assert_eq!(
        ask(
            &mut s,
            "copyStart",
            json!({"epoch":v["epoch"],"rects":[],"mode":"整表"})
        ),
        3
    );
    let rows = ask(&mut s, "copyChunk", json!({"epoch":v["epoch"],"index":0}));
    assert!(rows.as_str().unwrap().contains("全零"));
}
#[test]
fn 多页签交替查询翻页不冲突且修改映射后旧页签失效() {
    let mut s = Session::default();
    s.db = Some(sample());
    let a = ask(&mut s, "query", json!({"tabId":"a","q":{"page":"序时账"}}));
    let b = ask(
        &mut s,
        "query",
        json!({"tabId":"b","q":{"page":"序时账","redOnly":true}}),
    );
    assert_eq!(ask(&mut s, "page", a.clone())["rows"][0]["rowId"], "1");
    assert_eq!(ask(&mut s, "page", b)["rows"][0]["rowId"], "2");
    ask(&mut s, "config", json!({"key":"1122","rule":"项目"}));
    assert!(s
        .act("page", a, &crate::workspace::Desk::default())
        .is_err());
}
#[test]
fn 绝对值金额筛选同时命中大额正数与红字冲销() {
    let c = sample();
    assert_eq!(q(&c, json!({"amountMode":"abs","low":"100"})).len(), 2);
    assert_eq!(
        q(
            &c,
            json!({"amountMode":"signed_pair","low":"-99.9999","amountTol":"0.0001"})
        )
        .len(),
        2
    );
    assert_eq!(q(&c, json!({"exactAux":true,"aux":"客户:甲"})).len(), 0);
    assert_eq!(
        q(&c, json!({"exactAux":true,"aux":"客户:甲；项目:A"})).len(),
        1
    );
}
#[test]
fn 序时账多级排序按日期后按凭证号保持日期不动且原账逐笔余额不变() {
    let c = sample();
    for page in ["序时账", "明细"] {
        let t = q(
            &c,
            json!({"page":page,"code":"1122","sortKeys":[["day",false],["no",false]]}),
        );
        assert_eq!(t.ids.iter().map(|x| x.0).collect::<Vec<_>>(), [2, 1, 3]);
        if page == "明细" {
            assert_eq!(t.ids[1].1, Some(1000000));
        }
    }
}
#[test]
fn 旧版账套升级后勾选备注持久化() {
    let c = sample();
    let path = c.path().unwrap().to_owned();
    if c.query_row("select version from schema_version", [], |r| {
        r.get::<_, i64>(0)
    })
    .unwrap()
        == 7
    {
        c.execute_batch("alter table issues drop column evidence;alter table pending drop column note;alter table pending drop column tag;alter table pending drop column original_key;alter table marks drop column tag;alter table marks drop column note;update schema_version set version=4").unwrap();
    }
    drop(c);
    let mut s = Session::default();
    s.db = Some(db::open(path.as_ref()).unwrap());
    let a = ask(&mut s, "query", json!({"q":{}}));
    ask(
        &mut s,
        "mark",
        json!({"epoch":a["epoch"],"kind":"分录","key":"1","tag":"疑点","note":"核对"}),
    );
    drop(s);
    let c = db::open(path.as_ref()).unwrap();
    assert_eq!(
        db::audit::sets(&c, "SELECT tag,note FROM marks").unwrap()[0],
        ["疑点", "核对"]
    );
}

fn session(c: Connection) -> Session {
    let mut s = Session::default();
    s.db = Some(c);
    s
}
#[test]
fn 原账170_查账菜单直接读取制度标题() {
    let c = sample();
    db::put(&c, "制度:2026", "民非·2026新制度").unwrap();
    let mut s = session(c);
    assert_eq!(ask(&mut s, "info", json!({}))["profitTitle"], "业务活动表");
}
fn aux() -> Connection {
    let c = sample();
    c.execute_batch(
        "UPDATE entries SET dr=2000000 WHERE id=2;UPDATE entries SET dr=3000000 WHERE id=3;

UPDATE flows SET dr=6000000;",
    )
    .unwrap();
    c
}
#[test]
fn 一笔多维辅助原地按维度展开不重复加总() {
    let mut s = session(aux());
    for dim in ["客户", "项目"] {
        let v = ask(
            &mut s,
            "balanceAuxChildren",
            json!({"code":"1122","from":202601,"to":202601,"dimBy":dim}),
        );
        assert_eq!(
            v["rows"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["name"] == if dim == "客户" { "甲" } else { "A" })
                .unwrap()["closing"],
            "100.00"
        );
        assert_eq!(v["diff"]["closing"], "0.00");
    }
}
#[test]
fn 科目部分挂辅助时单列未指定辅助余额() {
    let mut s = session(aux());
    let v = ask(
        &mut s,
        "balanceAuxChildren",
        json!({"code":"1122","from":202601,"to":202601,"dimBy":"客户"}),
    );
    assert_eq!(v["unassigned"]["closing"], "300.00");
}
#[test]
fn 仅看第2级时全账合计仍含无下级一级科目且平衡灯准确() {
    let c = aux();
    c.execute_batch("INSERT INTO flows SELECT p,'112201',name,dr,cr,src,line,qty,min_unit,max_unit,rawp FROM flows WHERE code='1122';
UPDATE flows SET code='2202',name='应付账款',cr=dr,dr=0 WHERE code='1122';
INSERT INTO flows SELECT p,'1122',name,0,0,src,line,qty,min_unit,max_unit,rawp FROM flows WHERE code='112201'").unwrap();
    let v = q(&c, json!({"page":"余额","levelMode":"exact","level":2})).info();
    assert_eq!(v["count"], 1);
    assert_eq!(v["fullTotals"]["balanced"], true);
    assert_eq!(v["fullTotals"]["closingCr"], "600.00");
    assert_eq!(v["filteredTotals"]["closingCr"], "0.00");
}
#[test]
fn 正常企业名含未拆分字样不被误清洗() {
    let c = sample();
    c.execute_batch("update entries set dims='原文未拆分:甲未拆分公司；客户:未拆分:乙',extra='冲突 甲' where id=1").unwrap();
    let r = q(&c, json!({})).read(&c, 0, 1).unwrap();
    assert!(r[0][5].starts_with("甲未拆分公司；客户:未拆分:乙"));
    assert!(r[0][5].contains("辅助信息不一致"));
}
#[test]
fn 按客商跨科目汇总借贷分列不误抵销() {
    let c = sample();
    c.execute_batch("update entries set code='2202',name='应付账款',dims='供应商:甲',main='甲',party='甲',dr=0,cr=800000 where id=2").unwrap();
    let v = ask(
        &mut session(c),
        "partyCrossSummary",
        json!({"party":"甲","from":202601,"to":202601}),
    );
    assert_eq!(v["totalDr"], "100.00");
    assert_eq!(v["totalCr"], "80.00");
    assert_eq!(v["net"], "20.00");
}
#[test]
fn multiDimAccounts纯只读不写库() {
    let c = sample();
    c.execute_batch("pragma query_only=on").unwrap();
    let v = ask(&mut session(c), "multiDimAccounts", json!({}));
    assert_eq!(v[0]["auto"], "客户");
    assert_eq!(v[0]["dims"], json!(["客户", "项目"]));
}

#[test]
fn 凭证目录区分调整期空字与前导零() {
    let c = sample();
    c.execute_batch("UPDATE entries SET word='',no=CASE id WHEN 1 THEN '001' ELSE '1' END,rawp='202612',p=202612;
UPDATE entries SET rawp='202613',p=202613 WHERE id=3;
INSERT INTO entries(k,p,rawp,word,no,v) VALUES('J',202699,'202699','','1','x'),('J',202699,'2026-AA','','1','y')").unwrap();
    let mut s = session(c);
    assert_eq!(
        ask(&mut s, "voucherCatalog", json!({"year":2026}))["periods"],
        json!(["202612", "202613", "202699", "2026-AA"])
    );
    let v = ask(
        &mut s,
        "voucherCatalog",
        json!({"year":2026,"rawp":"202612","word":"","limit":1}),
    );
    assert_eq!(v["count"], 2);
    assert_eq!(v["numbers"][0]["v"], "v2");
}
#[test]
fn 多年报表取各年项目并集且只读绝不写库() {
    let c = sample();
    db::put(&c, "制度:2024", "银行·新准则").unwrap();
    c.execute_batch("PRAGMA query_only=ON").unwrap();
    let mut s = session(c);
    ask(
        &mut s,
        "reports",
        json!({"from":202601,"to":202601,"save":true,"readOnly":true,"edits":[{}]}),
    );
    let v = ask(
        &mut s,
        "reportsMultiYear",
        json!({"years":[2024,2026],"fromMonth":1,"toMonth":1}),
    );
    assert_eq!(v["columns"][0]["version"], "银行·新准则");
    for k in ["利息收入", "营业成本"] {
        assert!(
            v["income"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r[0] == k && r.as_array().unwrap().len() == 3),
            "{k}"
        );
    }
}
fn change() -> Value {
    json!({"year":2024,"version":"一般企业·新准则","patch":{"1122":"其他应收款"}})
}
fn books() -> Connection {
    let c = aux();
    c.execute_batch("INSERT INTO flows SELECT 202401,code,name,dr,cr,src,line,qty,min_unit,max_unit,'202401' FROM flows").unwrap();
    c
}
#[test]
fn 修改2024年映射不影响2026年且拦截过期保存() {
    let mut s = session(books());
    let mut a = change();
    let v = ask(&mut s, "previewMapping", a.clone());
    assert!(!v["changes"].as_array().unwrap().is_empty());
    a["baseRev"] = v["baseRev"].clone();
    ask(&mut s, "patchMapping", a.clone());
    assert!(s
        .act("patchMapping", a, &crate::workspace::Desk::default())
        .is_err());
    let c = s.db.as_ref().unwrap();
    assert_eq!(
        crate::reports::config(c, 2024, "一般企业·新准则")
            .unwrap()
            .maps["1122"]
            .item,
        "其他应收款"
    );
    assert!(!crate::reports::config(c, 2026, "一般企业·新准则")
        .unwrap()
        .maps
        .contains_key("1122"));
}
#[test]
fn 就地改归属拦截不明坏账准备归非资产类() {
    let c = books();
    c.execute_batch("UPDATE flows SET name='坏账准备'").unwrap();
    let mut a = change();
    a["patch"]["1122"] = json!("营业收入");
    assert!(session(c)
        .act("previewMapping", a, &crate::workspace::Desk::default())
        .unwrap_err()
        .to_string()
        .contains("资产"));
}
fn income() -> Connection {
    let c = book();
    for (y, cost) in [(2024, 600000), (2025, 500000)] {
        c.execute_batch(&format!("INSERT INTO sources(id,file,sheet) VALUES({y},'账','表');
INSERT INTO entries(k,p,rawp,day,word,no,v,code,name,memo,dr,cr,dims,main,party,qty,unit,price,fx,src,line,extra)
VALUES ('J',{y}01,'{y}01','{y}-01-01','记','1','{y}','6001','主营业务收入','销售',0,1000000,'','','','','','','',{y},1,''),
('J',{y}01,'{y}01','{y}-01-01','记','1','{y}','6401','主营业务成本','成本',{cost},0,'','','','','','','',{y},2,''),
('J',{y}01,'{y}01','{y}-01-01','记','1','{y}','1122','应收账款','应收',1000000-{cost},0,'客户:{y}公司','{y}公司','{y}公司','','','','',{y},3,'');")).unwrap();
    }
    c.execute_batch("INSERT INTO flows SELECT * FROM monthly")
        .unwrap();
    db::put(&c, db::balance::OPTION, "1").unwrap();
    c
}
#[test]
fn y07_人工拆分后财务分析票据作废() {
    let c = income();
    c.execute_batch("UPDATE entries SET code='1122',name='应收账款',dims='客户:乙',party='乙',main='乙' WHERE id=5;
        DELETE FROM flows; INSERT INTO flows SELECT * FROM monthly;").unwrap();
    let mut s = session(c);
    let a = json!({"from":202501,"to":202501,"kind":7,"rank":"销售收入"});
    let old = ask(&mut s, "finance", a.clone());
    let pairs = json!({"key":"2025","pairs":[[4,5,"50"],[4,6,"50"]]});
    ask(&mut s, "manual", pairs);
    let next = ask(&mut s, "auditOverview", json!({}));
    assert_eq!(next["revision"], old["revision"].as_u64().unwrap() + 1);
    assert!(s
        .act(
            "explain",
            json!({"ticket":old["ticket"]}),
            &crate::workspace::Desk::default()
        )
        .is_err());
    let new = ask(&mut s, "finance", a.clone());
    assert_ne!(new["ticket"], old["ticket"]);
    assert_eq!(new["revision"], next["revision"]);
    assert_ne!(new["rows"], old["rows"]);
    let export = |s: &mut Session, batch: bool| {
        let mut req = a.clone();
        req["exportScope"] = json!("整表");
        req["batch"] = json!(batch);
        let suite = crate::analysis::Suite::build(s.db.as_mut().unwrap(), &req).unwrap();
        let bytes =
            crate::analysis::excel::render(&suite.graph, &suite.sheets, &req, |_| Ok(())).unwrap();
        let mut book = Xlsx::new(Cursor::new(bytes)).unwrap();
        book.worksheet_range("往来及集中度分析").unwrap()
    };
    let single = export(&mut s, false);
    assert_eq!(single, export(&mut s, true));
    assert_eq!(new["rows"].as_array().unwrap().len(), 2);
    for (i, row) in new["rows"].as_array().unwrap().iter().enumerate() {
        let col = new["columns"]
            .as_array()
            .unwrap()
            .iter()
            .position(|p| p == 1)
            .unwrap();
        assert_eq!(row[col][1], 50.0);
        assert_eq!(single[(i + 2, col + 1)], Data::Float(50.0));
    }
}

#[test]
fn 收入成本按年展月与毛利率百分点() {
    let v = ask(
        &mut session(income()),
        "finance",
        json!({"from":202501,"to":202501,"kind":1}),
    );
    let y = &v["options"]["annual"][1];
    assert_eq!(y["months"].as_array().unwrap().len(), 1);
    assert_eq!(y["months"][0]["revenue"], 100.0);
    assert_eq!(y["months"][0]["marginPp"], 10.0);
    assert_eq!(y["margin"], 0.5);
    assert_eq!(y["marginPp"], 10.0, "两年同为一月，实际期间可比");
}

#[test]
fn y08_y09_费用摘要列按用途定位且缺年无比较() {
    let c = income();
    c.execute_batch(
        "UPDATE entries SET p=202601 WHERE p=202501;
        UPDATE entries SET code='6602',name='管理费用' WHERE code='6401';
        DELETE FROM flows; INSERT INTO flows SELECT * FROM monthly;",
    )
    .unwrap();
    let v = ask(
        &mut session(c),
        "finance",
        json!({"from":202601,"to":202601,"kind":2,"expenseBases":["营业收入","资产合计"]}),
    );
    let idx = v["ratioCols"][1].as_u64().unwrap() as usize;
    assert!(v["headers"][idx].as_str().unwrap().ends_with(" 占营业收入"));
    let fee = v["names"]
        .as_array()
        .unwrap()
        .iter()
        .position(|n| n == "管理费用")
        .unwrap();
    assert_eq!(v["rows"][fee][idx][1], 0.5);
    assert!(v["changeCols"][1].is_null());
}

#[test]
fn y10_同范围完整期间可比() {
    let v = ask(
        &mut session(income()),
        "finance",
        json!({"from":202401,"to":202501,"kind":1,"mode":"自定义期间","ranges":[[202401,202401],[202501,202501]]}),
    );
    assert_eq!(v["options"]["annual"][1]["marginPp"], 10.0);
}
#[test]
fn 往来集中度各年独立排名() {
    let v = ask(
        &mut session(income()),
        "finance",
        json!({"from":202501,"to":202501,"kind":7,"rank":"借方发生","rankMode":"per_year"}),
    );
    for i in 0..2 {
        assert!(v["options"]["rankings"][i]["names"][0]
            .as_str()
            .unwrap()
            .contains(&(2024 + i).to_string()));
    }
}
#[test]
fn 杜邦独立子树与历年同月() {
    let mut s = session(income());
    let v = ask(
        &mut s,
        "finance",
        json!({"from":202501,"to":202501,"kind":9}),
    );
    let f = v["options"]["dupont"][0]["children"].as_array().unwrap();
    assert_eq!(f.len(), 3);
    assert_eq!(f[2]["children"][1]["name"], "平均所有者权益");
    let m = ask(
        &mut s,
        "months",
        json!({"from":202401,"to":202612,"mode":"same_month","month":1}),
    );
    assert_eq!(m["periods"], json!([202401, 202501, 202601]));
    let m = ask(
        &mut s,
        "months",
        json!({"from":202401,"to":202612,"mode":"continuous"}),
    );
    assert_eq!(m["periods"].as_array().unwrap().len(), 36);
}

use crate::exporter::Selection;
use calamine::{Data, Reader, Xlsx};
use std::{io::Cursor, sync::Arc};
fn xlsx(bytes: Vec<u8>, name: &str) -> Xlsx<Cursor<Vec<u8>>> {
    let path = format!("target/界面契约-{}-{name}.xlsx", std::process::id());
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|mut f| std::io::Write::write_all(&mut f, &bytes))
        .unwrap();
    Xlsx::new(Cursor::new(bytes)).unwrap()
}
#[test]
fn 体检核实_导出回读状态备注及时间() {
    let c = sample();
    db::audit::refresh(&c, &[202601].into()).unwrap();
    let mut s = session(c);
    let page = ask(
        &mut s,
        "auditPage",
        json!({"revision":0,"auditItem":"凭证借贷"}),
    );
    ask(
        &mut s,
        "auditAck",
        json!({"items":[page["rows"][0]],"note":"已核对原账无误"}),
    );
    let page = ask(
        &mut s,
        "auditPage",
        json!({"revision":1,"auditItem":"凭证借贷","auditStatus":"已核实"}),
    );
    let row = &page["rows"][0];
    let mut w = xlsx(crate::reports::workbook(&json!({"title":"勾稽体检","headers":["科目","核实状态","核实备注","核实时间"],"rows":[[row["cells"][3],row["ackStatus"],row["ackNote"],row["ackAt"]]]})).unwrap(),"核实记录");
    let sheet = w.worksheet_range_at(0).unwrap().unwrap();
    let row = sheet
        .rows()
        .find(|r| r.iter().any(|c| c.to_string() == "已核对原账无误"))
        .unwrap();
    assert_eq!(row[row.len() - 3].to_string(), "已核实");
    assert_eq!(row.last().unwrap().to_string().len(), 19);
}
#[test]
fn 精简8列与6列余额表公式及推算说明() {
    let c = aux();
    for (n, cols) in [
        (6, vec![0, 1, 5, 6, 7, 9]),
        (8, vec![0, 1, 4, 5, 6, 7, 8, 9]),
    ] {
        let mut t = q(&c, json!({"page":"余额"}));
        t.cols[5] = "期初数".into();
        let rects = cols.into_iter().map(|i| [0, i, 0, i]).collect::<Vec<_>>();
        let sel = Selection::new(&c, Arc::new(t), &rects, "选区").unwrap();
        let mut w = xlsx(
            sel.render(&c, false, |_| Ok(())).unwrap(),
            &format!("余额{n}"),
        );
        let r = w.worksheet_range("科目余额表").unwrap();
        assert_eq!(r.width(), n);
        assert!(r[(0, 0)].to_string().contains(db::balance::SOURCE));
        assert_eq!(r[(2, n - 1)], Data::Float(600.));
        assert!(
            w.worksheet_formula("科目余额表")
                .unwrap()
                .used_cells()
                .count()
                >= 1
        );
    }
}
#[test]
fn 超过64列动态维度不越界() {
    let c = book();
    let mut t = db::query::Table::default();
    t.cols = (0..80).map(|i| format!("列{i}")).collect();
    t.rows.push(t.cols.clone());
    let s = Selection::new(&c, Arc::new(t), &[[0, 63, 0, 64], [0, 79, 0, 79]], "选区").unwrap();
    assert_eq!(s.cols, [63, 64, 79]);
    assert_eq!(s.copy(&c, 0).unwrap(), "列63\t列64\t列79\r\n");
}
#[test]
fn 三年并列两表合并导出同比基期准确() {
    let tables=["资产负债表","利润表"].map(|title|json!({"title":title,"headers":["项目","2024","2026","2025","变化","增长"],"colMeta":[{"role":"item"},{"role":"amount","year":2024},{"role":"amount","year":2026},{"role":"amount","year":2025},{"formulaRole":"delta","year":2026,"baseCol":3},{"formulaRole":"rate","year":2026,"baseCol":3}],"rows":[["测试","60","120","100","",""]]}));
    let mut w = xlsx(
        crate::reports::workbook(&json!({"tables":tables})).unwrap(),
        "两表",
    );
    for title in ["资产负债表", "利润表"] {
        let r = w.worksheet_range(title).unwrap();
        assert_eq!(r.width(), 6);
        assert_eq!(r[(2, 4)], Data::Float(20.));
        assert_eq!(r[(2, 5)], Data::Float(0.2));
        assert!(w
            .worksheet_formula(title)
            .unwrap()
            .get_value((2, 4))
            .unwrap()
            .contains("C3-D3"));
    }
}
#[test]
fn 单指标12月矩阵不误算1月减2月() {
    let mut h = vec!["科目".to_string()];
    let mut m = vec![json!({"role":"code"})];
    for i in 1..=12 {
        h.push(format!("{i}月"));
        m.push(json!({"period":202500+i,"role":"dr"}));
    }
    let row = (0..13).map(|i| i.to_string()).collect::<Vec<_>>();
    let mut w = xlsx(
        crate::reports::workbook(&json!({"title":"月间","headers":h,"colMeta":m,"rows":[row]}))
            .unwrap(),
        "月度",
    );
    assert_eq!(w.worksheet_range("月间").unwrap()[(2, 3)], Data::Float(3.));
    assert_eq!(w.worksheet_formula("月间").unwrap().used_cells().count(), 0);
}
#[test]
fn 十列重分类底稿小计与增值税() {
    let m = [
        "period", "code", "party", "group", "dir", "target", "status", "amount", "vat", "source",
    ]
    .map(|k| json!({"role":k}));
    let mut w=xlsx(crate::reports::workbook(&json!({"title":"重分类明细","headers":["时点","编码","客商","组","方向","转入","状态","金额","税额","来源"],"colMeta":m,"rows":[["202601","1","甲","往来","贷","应付","纳入","113","13","原账"],["202601","2","乙","往来","贷","应付","待核","20","2","原账"]]})).unwrap(),"重分类");
    let r = w.worksheet_range("重分类明细").unwrap();
    assert_eq!(r[(4, 7)], Data::Float(113.));
    assert_eq!(r[(4, 8)], Data::Float(13.));
    assert_eq!(
        w.worksheet_formula("重分类明细")
            .unwrap()
            .used_cells()
            .count(),
        2
    );
}

#[test]
fn 动态维度排序导出与旧翻页兼容() {
    let mut s = session(sample());
    let old = ask(&mut s, "query", json!({"q":{"page":"序时账"}}));
    let mut keys = (1..=70).map(|n| format!("分类{n}")).collect::<Vec<_>>();
    keys.push("项目".into());
    let a = ask(
        &mut s,
        "query",
        json!({"tabId":"dim","q":{"page":"序时账","dimKeys":keys,"sortKeys":[["dim:项目",true]]}}),
    );
    let page = ask(&mut s, "page", a.clone());
    assert_eq!(a["colKeys"][93], "dim:项目");
    assert_eq!(page["rows"][0]["cells"][93], "A");
    assert_eq!(page["rows"][0]["voucherKey"], "v2");
    let c = s.db.as_ref().unwrap();
    let t = q(
        c,
        json!({"page":"序时账","dimKeys":keys,"sortKeys":[["dim:项目",true]]}),
    );
    let sel = Selection::new(c, Arc::new(t), &[[0, 93, 2, 93]], "选区").unwrap();
    let mut w = xlsx(sel.render(c, false, |_| Ok(())).unwrap(), "动态维度");
    let r = w.worksheet_range_at(0).unwrap().unwrap();
    assert_eq!(r[(0, 0)].to_string(), "项目");
    assert_eq!(r[(2, 0)].to_string(), "A");
    assert_eq!(ask(&mut s, "page", old)[0][23], "1");
    ask(
        &mut s,
        "mark",
        json!({"tabId":"dim","epoch":a["epoch"],"kind":"分录","key":"1","tag":"检查","note":"原件"}),
    );
    assert_eq!(ask(&mut s, "page", a)["rows"][0]["note"], "原件");
}
#[test]
fn 只有客户余额时项目发生额有依据而余额留空() {
    let c = sample();
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,closing,dr,cr,src,line,qty,unit,price) VALUES('H',202601,'202601',202601,202601,'1122','应收账款','客户:甲',0,1000000,1000000,0,1,10,'','','')").unwrap();
    let v = db::balance::aux_children(&c, "1122", 202601, 202601, "项目").unwrap();
    assert!(v["rows"][0]["closing"].is_null());
    assert_eq!(v["rows"][0]["dr"], "100.00");
    assert_eq!(v["missingBalanceReason"], "无余额依据");
}
#[test]
fn 多年只读报表结果直接作为两表导出输入() {
    let mut c = income();
    let v = crate::reports::reports_multi_year(
        &mut c,
        &json!({"years":[2024,2025,2026],"fromMonth":1,"toMonth":1}),
    )
    .unwrap();
    let mut x = Xlsx::new(Cursor::new(crate::reports::workbook(&v).unwrap())).unwrap();
    for name in ["资产负债表", "利润表"] {
        assert_eq!(x.worksheet_range(name).unwrap().width(), 4)
    }
}
#[test]
fn 余额表有缺口时单列未指定并保留待核金额() {
    let c = book();
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,closing,dr,cr,src,line,qty,unit,price) VALUES('B',202601,'202601',202601,202601,'1122','应收账款','',0,3000000,3000000,0,1,1,'','',''),('H',202601,'202601',202601,202601,'1122','应收账款','客户:甲',0,2800000,2800000,0,1,10,'','','')").unwrap();
    let v = db::balance::aux_children(&c, "1122", 202601, 202601, "客户").unwrap();
    assert_eq!(v["unassigned"]["closing"], "20.00");
    assert_eq!(v["diff"]["closing"], "20.00");
    assert_eq!(v["unassigned"]["pending"], true);
}

#[test]
fn 同一年度分月查询只返回一组年度展开() {
    let mut s = session(income());
    let v = ask(
        &mut s,
        "finance",
        json!({"from":202401,"to":202412,"kind":1,"mode":"环比分析"}),
    );
    let a = v["options"]["annual"].as_array().unwrap();
    assert_eq!(a.len(), 1);
    assert_eq!(a[0]["revenue"], 100.0);
}
#[test]
fn 调整列顺序和标题后重分类小计仍按时点分开() {
    let m = ["period", "vat", "amount", "status", "target"].map(|role| json!({"role":role}));
    let data = json!({"tableKind":"reclass","title":"审核底稿","colMeta":m,"headers":["月份","税","转入","状态","目标"],"rows":[["202601","1","10","纳入","甲"],["202602","2","20","纳入","甲"]]});
    let mut w = Xlsx::new(Cursor::new(crate::reports::workbook(&data).unwrap())).unwrap();
    let r = w.worksheet_range("审核底稿").unwrap();
    assert_eq!(r[(4, 2)], Data::Float(10.0));
    assert_eq!(r[(5, 1)], Data::Float(2.0));
}
#[test]
fn 同名辅助清洗后仍能区分原始行标识() {
    let c = sample();
    c.execute_batch("UPDATE entries SET dims=CASE id WHEN 1 THEN '未拆分:甲' WHEN 2 THEN '原文未拆分:甲' ELSE '' END").unwrap();
    let t = q(&c, json!({"page":"辅助余额"}));
    let v = t.page(&c, 0).unwrap();
    assert_eq!(v["rows"][0]["cells"][3], "甲");
    assert_ne!(v["rows"][0]["rowId"], v["rows"][1]["rowId"]);
}
#[test]
fn 勾选备注升级兼容旧版二至四且不覆盖旧标签() {
    for version in 2..=4 {
        let path = format!(
            "target/旧契约-{}-{version}-{}.auditbook",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let c = Connection::open(&path).unwrap();
        c.execute_batch("CREATE TABLE schema_version(id INTEGER PRIMARY KEY,version INTEGER);INSERT INTO schema_version VALUES(1,1)").unwrap();
        c.execute_batch(include_str!("db/schema.sql")).unwrap();
        if version >= 3 {
            c.execute_batch(include_str!("db/flows.sql")).unwrap();
        }
        if version >= 4 {
            c.execute_batch(include_str!("db/原始期间.sql")).unwrap();
        }
        c.execute_batch("INSERT INTO marks VALUES('分录','123','历史')")
            .unwrap();
        drop(c);
        let c = db::open(path.as_ref()).unwrap();
        assert_eq!(
            db::audit::sets(&c, "SELECT summary,tag,note FROM marks").unwrap()[0],
            ["历史", "", ""]
        );
    }
}
#[test]
fn 分录备注和旧版切换勾选互相兼容() {
    let mut s = session(sample());
    let a = ask(&mut s, "query", json!({"tabId":"备注","q":{}}));
    let mut v = json!({"tabId":"备注","epoch":a["epoch"],"kind":"分录","key":"1","tag":"函证"});
    ask(&mut s, "mark", v.clone());
    v.as_object_mut().unwrap().remove("tag");
    v["note"] = json!("二次核实");
    ask(&mut s, "mark", v.clone());
    let page = ask(&mut s, "page", a.clone());
    assert_eq!(page["rows"][0]["tag"], "函证");
    assert_eq!(page["rows"][0]["note"], "二次核实");
    v.as_object_mut().unwrap().remove("note");
    ask(&mut s, "mark", v);
    assert!(ask(&mut s, "page", a)["rows"][0]["tag"].is_null());
}
#[test]
fn 辅助不平不能靠未挂的一笔强制抹平() {
    let c = aux();
    c.execute_batch("UPDATE flows SET dr=7000000").unwrap();
    let v = db::balance::aux_children(&c, "1122", 202601, 202601, "客户").unwrap();
    assert_eq!(v["diff"]["dr"], "100.00");
    assert_eq!(v["unassigned"]["pending"], true);
}

#[test]
fn 月度矩阵列重排并切换标题后仍用同期间的借贷() {
    let data = json!({"tableKind":"monthly","title":"科目矩阵","headers":["科目","一月净","二月借","一月贷","一月借"],"colMeta":[{"role":"code"},{"period":202501,"role":"net"},{"period":202502,"role":"dr"},{"period":202501,"role":"cr"},{"period":202501,"role":"dr"}],"rows":[["银行存款","","9","3","10"]]});
    let mut w = Xlsx::new(Cursor::new(crate::reports::workbook(&data).unwrap())).unwrap();
    assert_eq!(
        w.worksheet_range("科目矩阵").unwrap()[(2, 1)],
        Data::Float(7.)
    );
}
#[test]
fn 导出不同任务号独立取消() {
    let d = crate::workspace::Desk::default();
    let (a, n) = d.export_job(&json!("A")).unwrap();
    let (b, m) = d.export_job(&json!("B")).unwrap();
    d.cancel(Some(json!("B")));
    assert_eq!(a.load(std::sync::atomic::Ordering::SeqCst), n);
    assert_eq!(b.load(std::sync::atomic::Ordering::SeqCst), m + 1);
}
#[test]
fn 精确金额数值误差和红字区间() {
    let c = sample();
    let t = q(
        &c,
        json!({"amountMode":"exact","low":"100.0001","amountTol":0.0001}),
    );
    assert_eq!(t.ids, [(1, None)]);
    assert_eq!(
        q(
            &c,
            json!({"redOnly":true,"amountMode":"range","low":"-110","high":"-90"})
        )
        .ids,
        [(2, None)]
    );
}
#[test]
fn 实际改报表映射后页签和分析缓存一并失效() {
    let mut s = session(books());
    let a = ask(&mut s, "query", json!({"tabId":"甲","q":{"page":"余额"}}));
    let v = ask(
        &mut s,
        "finance",
        json!({"from":202401,"to":202401,"kind":9,"tabId":"乙"}),
    );
    let mut patch = change();
    patch["baseRev"] = ask(&mut s, "previewMapping", patch.clone())["baseRev"].clone();
    ask(&mut s, "patchMapping", patch);
    assert!(s
        .act("page", a.clone(), &crate::workspace::Desk::default())
        .is_err());
    assert!(s
        .act(
            "explain",
            json!({"ticket":v["ticket"],"tabId":"乙","index":0}),
            &crate::workspace::Desk::default()
        )
        .is_err());
    assert!(ask(&mut s, "info", json!({}))["revision"].as_u64() > a["revision"].as_u64());
}

#[test]
fn y02_精确科目保留期初() {
    let c = sample();
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price) VALUES('B',202601,'202601',202601,202601,'1122','应收账款','',500000,1,0,500001,1,4,'','','')").unwrap();
    for exact in [false, true] {
        let t = q(&c, json!({"page":"明细","code":"1122","exactCode":exact}));
        assert_eq!(t.opening, Some(500000));
        assert_eq!(t.ids[0].1, Some(1500000));
    }
}

#[test]
fn 选区金额_重叠红字大额保留万分位() {
    let c = sample();
    c.execute_batch("UPDATE entries SET dr=CASE id WHEN 1 THEN 1000000000000000003 WHEN 2 THEN -3 ELSE 1 END").unwrap();
    let t = Arc::new(q(&c, json!({})));
    let col = |s: &str| t.cols.iter().position(|v| v == s).unwrap();
    let i = col("借方金额");
    let r = Selection::new(&c, t.clone(), &[[0, i, 2, i], [1, i, 1, i]], "选区")
        .unwrap()
        .stats(&c)
        .unwrap();
    assert_eq!(r["numbers"], 3);
    assert_eq!(r["amount4"]["sum"], "1000000000000000001");
    assert_eq!(r["amount4"]["min"], "-3");
    assert_eq!(r["amount4"]["max"], "1000000000000000003");
    let j = col("科目编码");
    let text = Selection::new(&c, t, &[[0, j, 2, j]], "选区")
        .unwrap()
        .stats(&c)
        .unwrap();
    assert_eq!(text["count"], 3);
    assert_eq!(text["numbers"], 0);
    assert!(text["amount4"].is_null());
}

#[test]
fn y10_大额抵销保留一分() {
    let c = sample();
    c.execute_batch("UPDATE entries SET dr=CASE id WHEN 1 THEN 1000000000000000000 WHEN 2 THEN 100 ELSE -1000000000000000000 END").unwrap();
    let t = q(&c, json!({}));
    let i = t.cols.iter().position(|v| v == "借方金额").unwrap();
    let r = Selection::new(&c, Arc::new(t), &[[0, i, 2, i]], "选区")
        .unwrap()
        .stats(&c)
        .unwrap();
    assert_eq!(r["sum"], 0.01);
    assert_eq!(r["avg"], 0.01 / 3.);
    assert_eq!(r["min"], -1e14);
    assert_eq!(r["max"], 1e14);
    assert_eq!(r["count"], 3);
    assert_eq!(r["numbers"], 3);
}

#[test]
fn y14_旧人工与未识别维度可恢复() {
    let c = sample();
    c.execute_batch("update entries set dims='客户:甲'; update entries set code='3333',dims='原文未拆分:甲' where id=2").unwrap();
    for (rule, status) in [("项目", "待核"), ("客户", "已指定")] {
        db::put(&c, "rule:1122", rule).unwrap();
        let v = db::balance::multi_dim_accounts(&c).unwrap();
        assert_eq!(v[0]["status"], status);
        assert_eq!(v[1]["code"], "3333");
    }
    c.execute_batch("update entries set dims='' where code='1122'")
        .unwrap();
    assert_eq!(
        db::balance::multi_dim_accounts(&c).unwrap()[0]["status"],
        "待核"
    );
}

#[test]
fn y03_三年衔接保留两次差额() {
    let c = book();
    for (p, x) in [(202412, 100), (202501, 120), (202512, 120), (202601, 180)] {
        c.execute_batch(&format!("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price) VALUES('B',{p},'{p}',{p},{p},'1001','现金','',{x}0000,0,0,{x}0000,1,{p},'','','')")).unwrap();
    }
    let v = q(&c, json!({"page":"余额","from":202412,"to":202601}))
        .page(&c, 0)
        .unwrap();
    let r = &v["rows"][0];
    assert_eq!(r["carryDiff"], "60.00");
    let d = &r["carryDiffs"];
    assert_eq!(d[0]["year"], 2025);
    assert_eq!(d[0]["prevEnd"], "100.00");
    assert_eq!(d[0]["nextOpen"], "120.00");
    assert_eq!(d[0]["diff"], "20.00");
    assert_eq!(d[1]["year"], 2026);
    assert_eq!(d[1]["diff"], "60.00");
}

#[test]
fn r01_父子差额及漏报不能核平() {
    let c = book();
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price) VALUES
('B',202601,'202601',202601,202601,'1001','现金','',0,1000000,0,1000000,1,1,'','',''),
('B',202601,'202601',202601,202601,'100101','现金甲','',0,700000,0,700000,1,2,'','',''),
('B',202601,'202601',202601,202601,'2202','应付','',0,0,1000000,-1000000,1,3,'','','')").unwrap();
    db::audit::refresh(&c, &[202601].into()).unwrap();
    assert!(q(&c, json!({"page":"体检"}))
        .rows
        .iter()
        .any(|r| r[1] == "余额表发生平衡" && r[2] == "差额 -30.0000"));
    let totals = || q(&c, json!({"page":"余额"})).info()["fullTotals"].clone();
    let v = totals();
    assert_eq!(v["dr"], "100.00");
    assert_eq!(v["balanced"], false);
    assert_eq!(v["parentChildDiff"][0]["dr"], "30.00");
    assert!(v["balanceReason"].as_str().unwrap().contains("上下级"));
    c.execute_batch("update entries set dr=1000000,closing=1000000 where code='100101'")
        .unwrap();
    assert_eq!(totals()["balanced"], true);
    c.execute_batch("update entries set dr=null,cr=null where code='100101'")
        .unwrap();
    assert_ne!(totals()["balanced"], true);
}

#[test]
fn r03_单列期初期末贷方保持负数() {
    let c = book();
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price) VALUES
    ('B',202601,'202601',202601,202601,'2202','应付账款','',-1000000,0,0,-1000000,1,1,'','',''),
    ('H',202601,'202601',202601,202601,'2202','应付账款','供应商:甲',-1000000,0,0,-1000000,1,2,'','','')").unwrap();
    for page in ["余额", "辅助余额"] {
        let t = q(&c, json!({"page":page}));
        assert_eq!(t.rows[0][8], "贷");
        let t = Arc::new(t);
        let mut full = Selection::new(&c, t.clone(), &[[0, 0, 0, 9]], "选区").unwrap();
        full.net = true;
        let mut wb = Xlsx::new(Cursor::new(full.render(&c, false, |_| Ok(())).unwrap())).unwrap();
        let sheet = wb.sheet_names()[0].clone();
        let values = wb.worksheet_range(&sheet).unwrap();
        assert_eq!(values[(2, 5)], Data::Float(-100.));
        assert_eq!(values[(2, 9)], Data::Float(-100.));
        assert!(!wb.worksheet_formula(&sheet).unwrap().is_empty());
        for j in [5, 9] {
            let sel = Selection::new(&c, t.clone(), &[[0, j, 0, j]], "选区").unwrap();
            let mut w = Xlsx::new(Cursor::new(sel.render(&c, false, |_| Ok(())).unwrap())).unwrap();
            assert_eq!(
                w.worksheet_range_at(0).unwrap().unwrap()[(2, 0)],
                Data::Float(-100.)
            );
            assert!(String::from_utf8(sel.render(&c, true, |_| Ok(())).unwrap())
                .unwrap()
                .contains("-100.00"));
            let mut pair = Selection::new(&c, t.clone(), &[[0, j - 1, 0, j]], "选区").unwrap();
            assert!(
                String::from_utf8(pair.render(&c, true, |_| Ok(())).unwrap())
                    .unwrap()
                    .contains("贷,100.00")
            );
            pair.net = true;
            assert!(
                String::from_utf8(pair.render(&c, true, |_| Ok(())).unwrap())
                    .unwrap()
                    .contains("贷,-100.00")
            );
        }
    }
}

#[test]
fn r05_撤销恢复人工负号和合计() {
    let c = income();
    c.execute_batch("update flows set cr=720780000 where code='6001' and p=202501")
        .unwrap();
    let mut s = session(c);
    let old = json!({"item":"营业收入","side":-1,"show":-1,"add":-1,"kind":"收入"});
    let req = json!({"from":202501,"to":202501,"version":"一般企业·新准则","readOnly":true});
    let mut start = req.clone();
    start["readOnly"] = json!(false);
    start["save"] = json!(true);
    start["settings"] = json!({"maps":{"6001":old}});
    let before = ask(&mut s, "reports", start);
    for value in [json!("营业外收入"), old.clone()] {
        let mut a = json!({"year":2025,"version":req["version"],"patch":{"6001":value}});
        a["baseRev"] = ask(&mut s, "previewMapping", a.clone())["baseRev"].clone();
        ask(&mut s, "patchMapping", a);
    }
    let v = ask(&mut s, "reports", req);
    assert_eq!(v["settings"]["maps"]["6001"], old);
    assert_eq!(v["income"], before["income"]);
    assert!(v["income"].to_string().contains("-72078.00"));
}

#[test]
fn r06_旧整体预览不能覆盖新归属() {
    let mut s = session(books());
    let mut a = change();
    let mut old = json!({"from":202401,"to":202412,"version":a["version"],"readOnly":true});
    let v = ask(&mut s, "reports", old.clone());
    a["baseRev"] = v["baseRev"].clone();
    ask(&mut s, "patchMapping", a);
    old["readOnly"] = json!(false);
    old["save"] = json!(true);
    old["baseRev"] = v["baseRev"].clone();
    old["settings"] = v["settings"].clone();
    assert!(s
        .act("reports", old, &crate::workspace::Desk::default())
        .is_err_and(|e| e.to_string().contains("冲突")));
    assert_eq!(
        ask(
            &mut s,
            "reports",
            json!({"from":202401,"to":202412,"readOnly":true})
        )["settings"]["maps"]["1122"]["item"],
        "其他应收款"
    );
}

#[test]
fn r07_偏好只更新指定字段并拒绝旧版本() {
    let mut s = session(books());
    let align = json!([{"year":2023,"code":"1002","name":"独立复核"}]);
    let a = ask(
        &mut s,
        "analysisPrefs",
        json!({"save":true,"align":align,"merges":["甲"]}),
    );
    let b = ask(
        &mut s,
        "analysisPrefs",
        json!({"save":true,"alerts":false,"baseRev":a["baseRev"]}),
    );
    assert_eq!(b["align"], align);
    assert_eq!(b["merges"], json!(["甲"]));
    assert!(s
        .act(
            "analysisPrefs",
            json!({"save":true,"baseRev":a["baseRev"],"align":[]}),
            &crate::workspace::Desk::default()
        )
        .is_err());
    assert_eq!(ask(&mut s, "analysisPrefs", json!({})), b);
}

#[test]
fn y01_主图按分月与自定义期间取数() {
    let c = income();
    c.execute_batch("insert into flows select 202502,code,name,dr,cr,src,line,qty,min_unit,max_unit,'202502' from flows where p=202501").unwrap();
    let mut s = session(c);
    for mode in ["分月分季度", "自定义期间"] {
        let v = ask(
            &mut s,
            "finance",
            json!({"kind":1,"from":202501,"to":202501,"mode":mode,"ranges":[[202501,202501]]}),
        );
        let y = &v["options"]["annual"][0];
        assert_eq!(y["revenue"], 100.0);
        assert_eq!(y["months"].as_array().unwrap().len(), 1);
        assert_eq!(y["months"][0]["period"], 202501);
    }
    let v = ask(
        &mut s,
        "finance",
        json!({"kind":1,"from":202501,"to":202501}),
    );
    assert_eq!(v["options"]["annual"][1]["revenue"], 200.0);
}

#[test]
fn y07_十二期独立排名后仍可联查并导出十表() {
    let c = income();
    for p in 202502..=202512 {
        c.execute_batch(&format!("insert into entries(k,p,rawp,day,word,no,v,code,name,memo,dr,cr,dims,main,party,qty,unit,price,fx,src,line,extra) select k,{p},'{p}',day,word,no,'{p}',code,name,memo,dr,cr,dims,main,party,qty,unit,price,fx,src,line,extra from entries where p=202501;insert into flows select * from monthly where p={p}")).unwrap();
    }
    let mut s = session(c);
    let mut req = json!({"tabId":"主表","kind":7,"rank":"借方发生","mode":"分月分季度","from":202501,"to":202512,"rankMode":"per_year"});
    let v = ask(&mut s, "finance", req.clone());
    let rankings = v["options"]["rankings"].as_array().unwrap();
    assert_eq!(rankings.len(), 12);
    for (i, r) in rankings.iter().enumerate() {
        assert_eq!(r["period"]["from"], 202501 + i);
        assert!(r["names"][0].as_str().unwrap().contains("2025"));
        ask(
            &mut s,
            "finance",
            json!({"tabId":format!("主表-rank-{i}"),"kind":7,"from":202501+i,"to":202501+i,"mode":"分月分季度","rankMode":"per_year"}),
        );
    }
    ask(
        &mut s,
        "explain",
        json!({"tabId":"主表","ticket":v["ticket"],"index":rankings[11]["rows"][0][0][0]}),
    );
    req["batch"] = json!(true);
    req["exportScope"] = json!("整表");
    req["rankMode"] = json!("latest");
    let suite = crate::analysis::Suite::build(s.db.as_mut().unwrap(), &req).unwrap();
    let mut w = xlsx(
        crate::analysis::excel::render(&suite.graph, &suite.sheets, &req, |_| Ok(())).unwrap(),
        "十表",
    );
    let mut names = suite
        .sheets
        .iter()
        .map(|t| t.title.clone())
        .collect::<Vec<_>>();
    names.push("计算基准".into());
    assert_eq!(w.sheet_names(), names);
    assert_eq!(names.len(), 15);
    assert_eq!(
        &names[..5],
        ["资产结构", "负债结构", "权益结构", "资本结构", "损益结构"]
    );
    let values = w.worksheet_range("收入成本分析").unwrap();
    assert_eq!(values[(2, 0)].to_string(), "营业收入");
    assert_eq!(values[(2, 1)].to_string(), "100");
    assert_eq!(values[(4, 1)].to_string(), "50");
    assert!(w
        .worksheet_formula("收入成本分析")
        .unwrap()
        .rows()
        .flatten()
        .any(|s| s.contains("B3-B4")));
    assert!(w
        .worksheet_range("计算基准")
        .unwrap()
        .rows()
        .any(|r| r[1].to_string() == "资产合计"));
}

fn 分级配对账套() -> Session {
    let c = book();
    c.execute_batch(
        r"INSERT INTO entries(k,p,rawp,v,code,name,dr,cr,top_code,top_name) VALUES
        ('J',202601,'202601','v1','1002.01','甲户',300001,0,NULL,NULL),
        ('J',202601,'202601','v1','1002.02','乙户',200000,0,NULL,NULL),
        ('J',202601,'202601','v1','1122.01.01','甲项',0,300001,NULL,NULL),
        ('J',202601,'202601','v1','1122.02','乙项',0,200000,NULL,NULL),
        ('J',202601,'202601','v2','1002','银行存款',0,100000,NULL,NULL),
        ('J',202601,'202601','v2','1122','应收账款',100000,0,NULL,NULL),
        ('J',202601,'202601','v3','1002.02','乙户',400000,0,NULL,NULL),
        ('J',202601,'202601','v3','122101','单位',0,400000,'1221','其他应收款'),
        ('J',202601,'202601','v4','1002.01','甲户',50000,0,NULL,NULL),
        ('J',202601,'202601','v5','10020','相似编码',90000,0,NULL,NULL),
        ('J',202601,'202601','v5','1122','应收账款',0,90000,NULL,NULL),
        ('B',202601,'202601','','1122.01','甲类',0,0,NULL,NULL),
        ('J',202601,'202601','v6','1002.01','甲户',60000,0,NULL,NULL),
        ('J',202601,'202601','v6','224101','其他应付款\个人',0,60000,NULL,NULL);
        INSERT INTO allocation(v,i,j,a,b,why) VALUES
        ('v1',1,3,300001,-300001,'直接'),('v2',6,5,100000,-100000,'人工'),
        ('v1',2,4,200000,-200000,'分配'),('v3',7,8,400000,-400000,'直接'),
        ('v4',9,9,50000,0,'待核'),('v5',10,11,90000,-90000,'直接'),
        ('v6',13,14,60000,-60000,'直接');",
    )
    .unwrap();
    session(c)
}

#[test]
fn 对方分级合并子户并跨明细去重凭证() {
    let mut s = 分级配对账套();
    let req = json!({"from":202601,"to":202601,"accountScope":"1002"});
    let data = ask(&mut s, "pairGroups", req.clone());
    assert_eq!(data["accountDirection"], "借");
    let rows = data["groups"].as_array().unwrap();
    assert!(rows.iter().all(|r| r["code"] == "1002"));
    let group = |code: &str| rows.iter().find(|r| r["peerCode"] == code).unwrap();
    let root = group("1122");
    assert_eq!(root["count"], 3);
    assert_eq!(root["voucherCount"], 2);
    assert_eq!(root["debit"], "50.0001");
    assert_eq!(root["credit"], "10.00");
    assert_eq!(root["types"], json!(["人工确认", "按规则分配", "直接对应"]));
    assert_eq!(group("1122.01")["peer"], "甲类");
    assert_eq!(group("1122.01.01")["parents"], json!(["1122", "1122.01"]));
    assert_eq!(group("1122.01.01")["level"], 3);
    assert_eq!(group("1122.01.01")["hasChildren"], false);
    assert_eq!(group("1122.01")["hasChildren"], true);
    assert_eq!(group("1221")["peer"], "其他应收款");
    assert_eq!(group("2241")["peer"], "其他应付款");
    assert_eq!(group("")["types"], json!(["尚未确定"]));
    assert_eq!(rows.len(), 9);
    for row in rows {
        let mut detail = req.clone();
        detail["peerScope"] = row["peerCode"].clone();
        let page = ask(&mut s, "pairs", detail);
        assert_eq!(page["total"], row["count"].to_string());
        assert_eq!(page["debit"], row["debit"]);
        assert_eq!(page["credit"], row["credit"]);
    }
}

#[test]
fn 对方分级首笔缺一级名称仍使用其他明细的一级信息() {
    let mut s = 分级配对账套();
    s.db.as_ref()
        .unwrap()
        .execute_batch(
            "INSERT INTO entries(k,p,rawp,v,code,name,dr,cr) VALUES
        ('J',202601,'202601','v0','1002.02','乙户',50000,0),
        ('J',202601,'202601','v0','122102','个人',0,50000);
        INSERT INTO allocation(v,i,j,a,b,why) VALUES('v0',15,16,50000,-50000,'直接');",
        )
        .unwrap();
    let req = json!({"from":202601,"to":202601,"accountScope":"1002.02"});
    let data = ask(&mut s, "pairGroups", req);
    let row = data["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["peerCode"] == "1221")
        .unwrap();
    assert_eq!(row["peer"], "其他应收款");
    assert_eq!(row["debit"], "45.00");
}

#[test]
fn 对方分级导出回读父子行占比与明细双方科目() {
    let summary = json!({
        "title":"对方科目分析",
        "headers":["本方科目","对方科目","借方流入","借方占比"],
        "colMeta":[{"role":"text"},{"role":"text"},{"role":"amount"},{"role":"amount"}],
        "rows":[["1002 银行存款","1122 应收账款","50.00","50.00%"],
                ["1002 银行存款","1122.01 甲类","30.00","30.00%"]]
    });
    let detail = json!({
        "title":"对方科目分析",
        "headers":["期间","凭证字号","摘要","本方科目","对方科目","借方金额"],
        "rows":[["202601","记-1","收款","1002.01 银行存款 / 甲户","1122.01 应收账款 / 甲类","30.00"]]
    });
    let read = |data: &Value, name: &str| {
        let bytes = crate::analysis::excel::snapshot(data, |_| Ok(())).unwrap();
        xlsx(bytes, name).worksheet_range("对方科目分析").unwrap()
    };
    let table = read(&summary, "对方分级汇总");
    for (peer, share) in [("1122 应收账款", "0.5"), ("1122.01 甲类", "0.3")] {
        let row = table.rows().find(|r| r[1].to_string() == peer).unwrap();
        assert_eq!(row[3].to_string(), share);
    }
    let table = read(&detail, "对方分级明细");
    let row = table.rows().find(|r| r[1].to_string() == "记-1").unwrap();
    assert_eq!(row[3].to_string(), "1002.01 银行存款 / 甲户");
    assert_eq!(row[4].to_string(), "1122.01 应收账款 / 甲类");
}

#[test]
fn 对方分级按本方科目方向返回借贷口径() {
    let mut s = 分级配对账套();
    s.db.as_ref()
        .unwrap()
        .execute_batch(
            "INSERT INTO entries(k,p,rawp,code,name,closing) VALUES
        ('B',202601,'202601','2221','应交税费',10000),
        ('B',202601,'202601','2221.01','应交税费/应交增值税',10000),
        ('B',202601,'202601','1231','坏账准备',-5000),
        ('B',202601,'202601','1602','累计折旧',-5000),
        ('B',202601,'202601','4003','库存股',5000),
        ('B',202601,'202601','5001','主营业务收入',0),
        ('B',202601,'202601','6602','管理费用',0),
        ('B',202601,'202601','4103','本年利润',0),
        ('B',202601,'202601','6901','以前年度损益调整',0),
        ('B',202601,'202601','3001','清算资金往来',0),
        ('B',202601,'202601','9901','自定义暂挂',-8000);",
        )
        .unwrap();
    for (code, expected) in [
        ("1002", "借"),
        ("1002.01", "借"),
        ("2221", "贷"),
        ("2221.01", "贷"),
        ("1231", "贷"),
        ("1602", "贷"),
        ("4003", "借"),
        ("5001", "贷"),
        ("6602", "借"),
        ("4103", ""),
        ("6901", ""),
        ("3001", ""),
        ("9901", "贷"),
    ] {
        let data = ask(
            &mut s,
            "pairGroups",
            json!({"from":202601,"to":202601,"accountScope":code}),
        );
        assert_eq!(data["accountDirection"], expected, "科目 {code} 方向不符");
    }
}

#[test]
fn 对方分级双击各级包含本级直记且未定单列() {
    let mut s = 分级配对账套();
    for (account, peer, ids) in [
        ("1002", "1122", vec!["1", "2", "5"]),
        ("1002", "1122.01", vec!["1"]),
        ("1002", "1122.01.01", vec!["1"]),
        ("1002.02", "1122", vec!["2"]),
        ("1002", "1221", vec!["7"]),
        ("1002", "", vec!["9"]),
        ("1002.02", "", vec![]),
        ("1002", "1122'", vec![]),
    ] {
        let req = json!({"from":202601,"to":202601,"accountScope":account,"peerScope":peer});
        let data = ask(&mut s, "pairs", req);
        let rows = data["rows"].as_array().unwrap();
        assert_eq!(
            rows.iter()
                .map(|r| r[2].as_str().unwrap())
                .collect::<Vec<_>>(),
            ids
        );
    }
}

#[test]
fn y09_同名对方按编码汇总() {
    let c = income();
    c.execute_batch("update entries set name='同名科目' where id in (1,2);insert into entries(k,p,rawp,code,name,cr) values('J',202401,'202401','6602','同名科目',400000);update entries set dr=0,cr=400000 where id in (1,2);insert into allocation(v,i,j,a,b,why) select '2024',3,id,400000,-400000,'测试' from entries where id in (1,2,7)").unwrap();
    let mut s = session(c);
    let req = json!({"from":202401,"to":202401,"code":"1122"});
    let list = ask(&mut s, "pairs", req.clone());
    assert_eq!(list["rows"][0][16], "6001");
    let g = ask(&mut s, "pairGroups", req.clone());
    assert_eq!(g["groups"][0]["voucherCount"], 1);
    assert_eq!(g["groups"][0]["types"], json!(["按规则分配"]));
    let mut detail = req;
    detail["peerCode"] = json!("6401");
    detail["structured"] = json!(true);
    let v = ask(&mut s, "pairs", detail);
    assert_eq!(v["total"], "1");
    assert_eq!(v["rows"][0]["peerCode"], "6401");
    let rows = g["groups"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    for (r, code) in rows.iter().zip(["6001", "6401", "6602"]) {
        assert_eq!(r["peerCode"], code);
        assert_eq!(r["code"], "1122");
        assert_eq!(r["debit"], "40.00");
        assert_eq!(r["count"], 1);
    }
}

#[test]
fn r08_签名变化与旧账重复均可恢复标签备注() {
    for (kind, key) in [("凭证", "v2"), ("分录", "1")] {
        let mut c = sample();
        db::audit::mark_details(&mut c, kind, key, Some("待复核"), Some("合同编号三")).unwrap();
        c.execute_batch("create temp table scope(k,rawp);insert into scope values('J','202601')")
            .unwrap();
        if kind == "分录" {
            c.execute_batch("insert into entries(k,p,rawp,day,word,no,v,code,name,memo,dr,dims,main,party,qty,unit,price,fx,src,line,extra) select k,p,rawp,day,word,no,v,code,name,memo,dr,dims,main,party,qty,unit,price,fx,src,line,extra from entries where id=1").unwrap();
            db::audit::suspend_duplicates(&c).unwrap();
        }
        c.execute_batch("update entries set memo='变化' where id=1")
            .unwrap();
        db::audit::restore(&c).unwrap();
        let path = c.path().unwrap().to_string();
        drop(c);
        let mut s = session(db::open(path.as_ref()).unwrap());
        assert!(
            db::audit::sets(s.db.as_ref().unwrap(), "select * from pending").unwrap()[0]
                .contains(&"合同编号三".to_owned())
        );
        let list = ask(&mut s, "pendingMarks", json!({}));
        let r = &list[0];
        assert_eq!(r["originalKey"], key);
        assert_eq!(r["tag"], "待复核");
        assert_eq!(r["note"], "合同编号三");
        assert!(s
            .act(
                "restorePending",
                json!({"id":r["id"],"key":"不存在"}),
                &crate::workspace::Desk::default()
            )
            .is_err());
        ask(&mut s, "restorePending", json!({"id":r["id"],"key":key}));
        assert_eq!(ask(&mut s, "pendingMarks", json!({})), json!([]));
        assert_eq!(
            db::audit::sets(
                s.db.as_ref().unwrap(),
                "select kind,key,tag,note from marks"
            )
            .unwrap()[0],
            [kind, key, "待复核", "合同编号三"]
        );
    }
}

#[test]
fn r08_旧五版已有挂起记录原样保留() {
    let c = sample();
    let path = c.path().unwrap().to_string();
    if db::audit::sets(&c, "select version from schema_version").unwrap()[0][0] == "7" {
        c.execute_batch("alter table issues drop column evidence;alter table pending drop column note;alter table pending drop column tag;alter table pending drop column original_key;update schema_version set version=5").unwrap();
    }
    c.execute_batch("insert into pending(kind,summary,reason) values('凭证','旧签名','待核')")
        .unwrap();
    drop(c);
    let c = db::open(path.as_ref()).unwrap();
    assert_eq!(
        db::audit::sets(
            &c,
            "select summary,reason,tag,note,original_key from pending"
        )
        .unwrap()[0],
        ["旧签名", "待核", "", "", ""]
    );
}

#[test]
fn r10_筛选排序去重并按全账科目客商翻页() {
    let c = sample();
    c.execute_batch("update entries set party='甲',code='2202' where id=3;insert into entries(k,p,rawp,day,word,no,v,code,dr,party) values('J',202601,'202601','2026-01-02','记','2','v2','1122',2,'甲')").unwrap();
    let mut s = session(c);
    let tab = ask(
        &mut s,
        "query",
        json!({"tabId":"序","q":{"page":"序时账","sortKeys":[["dr",true]]}}),
    );
    for (scope, total, idx, prev, next) in [
        ("filter", 3, 0, "", "v0"),
        ("account", 2, 1, "v1", ""),
        ("party", 2, 1, "v0", ""),
        ("all", 3, 2, "v1", ""),
    ] {
        let a = json!({"tabId":"序","epoch":tab["epoch"],"scope":scope,"key":"v2","source":"4"});
        let r = ask(&mut s, "voucherNav", a.clone());
        assert_eq!(r["index"], idx);
        assert_eq!(r["total"], total);
        assert_eq!(r["current"]["source"], "4");
        assert_eq!(r["current"]["count"], 2);
        assert_eq!(r["prev"]["v"].as_str().unwrap_or(""), prev);
        assert_eq!(r["next"]["v"].as_str().unwrap_or(""), next);
        if scope == "filter" {
            assert_eq!(r["next"]["source"], "3");
            let mut at = a;
            at["index"] = json!(2);
            assert_eq!(ask(&mut s, "voucherAt", at)["current"]["v"], "v1");
        }
    }
    let a = ask(
        &mut s,
        "query",
        json!({"tabId":"序","q":{"page":"序时账","redOnly":true}}),
    );
    assert!(s
        .act(
            "voucherNav",
            json!({"tabId":"序","epoch":tab["epoch"],"key":"v2"}),
            &crate::workspace::Desk::default()
        )
        .is_err());
    assert_eq!(
        ask(
            &mut s,
            "voucherNav",
            json!({"tabId":"序","epoch":a["epoch"],"key":"v1"})
        )["total"],
        1
    );
}

#[test]
fn r02_体检直接给累计金额范围来源及调整期() {
    let c = book();
    c.execute_batch("insert into sources(id,file,sheet) values(1,'凭证文件','日记账'),(2,'余额文件','余额');
insert into entries(k,p,rawp,firstp,cover,code,name,opening,dr,cr,closing,src,line,v) values
('J',202601,'202601',202601,202601,'1001','现金',null,1000001,0,null,1,1,'1'),
('J',202602,'202602',202602,202602,'1001','现金',null,1000000,0,null,1,2,'2'),
('B',202602,'202602',202601,202602,'1001','现金',0,2200001,0,2100001,2,3,''),
('H',202602,'202602',202601,202602,'1001','现金',0,1000000,0,1000000,2,4,''),
('B',202612,'202612',202612,202613,'1001','现金',0,30000,0,30000,2,5,''),
('J',202613,'202613',202613,202613,'1001','现金',null,30000,0,null,1,6,'3'),
('J',202699,'2026-AA',202699,202699,'1001','现金',null,10000,0,null,1,7,'4'),
('B',202701,'202701',202701,202701,'1001','现金',50000,0,0,50000,2,8,'');insert into flows select * from monthly;").unwrap();
    db::audit::refresh(&c, &[202602, 202612, 202701].into_iter().collect()).unwrap();
    let v = q(&c, json!({"page":"体检"})).page(&c, 0).unwrap();
    let get = |p: &str, item: &str| {
        v["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["cells"][0] == p && r["cells"][1] == item)
            .unwrap()
    };
    let r = get("202602", "账表发生核对");
    assert_eq!(r["cells"][2], "借差 20.0000 贷差 0.0000");
    assert_eq!(r["bookAmount"], "200.0001");
    assert_eq!(r["refAmount"], "220.0001");
    assert_eq!(r["status"], "有差异");
    assert_eq!(
        &r["cells"].as_array().unwrap()[9..],
        &["220.0001", "0.00", "200.0001", "0.00", "20.00", "0.00"]
    );
    assert_eq!(r["bookDr"], "200.0001");
    assert_eq!(r["refCr"], "0.00");
    assert_eq!(r["from"], 202601);
    assert_eq!(r["to"], 202602);
    assert_eq!(r["bookSource"]["file"], "凭证文件");
    assert_eq!(r["refSource"]["line"], 3);
    for (item, x, y) in [
        ("序时账全表", "100.00", "0.00"),
        ("凭证借贷", "100.00", "0.00"),
        ("科目余额变动", "220.0001", "210.0001"),
        ("辅助余额核对", "210.0001", "100.00"),
    ] {
        let r = get("202602", item);
        assert_eq!(r["bookAmount"], x, "{item}");
        assert_eq!(r["refAmount"], y);
        assert!(r["bookSource"].is_object() && r["refSource"].is_object());
    }
    let r = get("202612", "账表发生核对");
    assert_eq!(r["adjustments"], json!(["202613"]));
    assert_eq!(r["bookDr"], "3.00");
    let r = get("202701", "跨年衔接");
    assert_eq!(r["bookAmount"], "4.00");
    assert_eq!(r["refAmount"], "5.00");
    assert_eq!(r["delta"], "1.00");
    assert_eq!(r["adjustments"], json!(["2026-AA"]));
}

#[test]
fn r09_全局取消覆盖独立任务() {
    use std::sync::atomic::Ordering::SeqCst;
    let d = crate::workspace::Desk::default();
    let jobs = [json!("甲"), json!("乙"), Value::Null].map(|id| d.export_job(&id).unwrap());
    d.cancel(None);
    assert_eq!(jobs.each_ref().map(|(j, n)| j.load(SeqCst) - n), [1, 1, 1]);
}

#[test]
fn r09_写盘中关账等待退出且不留下文件() {
    use std::sync::atomic::Ordering::SeqCst;
    let d = crate::workspace::Desk::default();
    let mut s = session(sample());
    let dir =
        std::path::PathBuf::from(s.db.as_ref().unwrap().path().unwrap()).with_extension("导出");
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("结果.csv");
    let (job, generation) = d.export_job(&json!("页签")).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            let mut ticks = 0;
            d.write_export(&path, &vec![1; 4 * 1024 * 1024], || {
                ticks += 1;
                if ticks == 3 {
                    tx.send(()).unwrap();
                    let start = std::time::Instant::now();
                    while job.load(SeqCst) == generation && start.elapsed().as_secs() < 5 {
                        std::thread::yield_now();
                    }
                }
                anyhow::ensure!(job.load(SeqCst) == generation, "已取消导出");
                Ok(())
            })
        });
        rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        s.act("close", json!({}), &d).unwrap();
        assert!(worker.join().unwrap().is_err());
    });
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    d.write_export(&path, b"ok", || Ok(())).unwrap();
    assert!(d.write_export(&path, b"bad", || Ok(())).is_err());
    assert_eq!(std::fs::read(path).unwrap(), b"ok");
}

#[test]
fn r02_升级旧账可直接查看原有体检金额() {
    let c = sample();
    db::audit::refresh(&c, &[202601].into()).unwrap();
    let path = c.path().unwrap().to_owned();
    c.execute_batch("alter table issues drop column evidence; alter table pending drop column note;alter table pending drop column tag;alter table pending drop column original_key;update schema_version set version=5").unwrap();
    drop(c);
    let c = db::open(path.as_ref()).unwrap();
    let r = q(&c, json!({"page":"体检","search":"序时账全表"}))
        .page(&c, 0)
        .unwrap();
    assert_eq!(r["rows"][0]["bookAmount"], "0.0001");
    assert_eq!(r["rows"][0]["refAmount"], "0.00");
}

#[test]
fn r10_大表四种范围定位() {
    let c = if let Some(file) = std::env::var_os("LEDGER_STAGE3_BOOK") {
        Connection::open_with_flags(file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap()
    } else {
        let c = book();
        c.execute_batch("INSERT INTO sources(id,file,sheet) VALUES(1,'原账','表');
WITH RECURSIVE s(i) AS (SELECT 0 UNION ALL SELECT i+1 FROM s WHERE i<9999)
INSERT INTO entries(k,p,rawp,day,word,no,v,code,name,memo,dr,cr,dims,main,party,qty,unit,price,fx,src,line,extra)
SELECT 'J',202601,'202601','2026-01-01','记',printf('%06d',i/2),printf('%06d',i/2),CASE WHEN i%2=0 THEN '001' ELSE '002' END,'科目','测试',1-i%2,i%2,'客户:甲','甲','甲','','','','',1,i+1,'' FROM s").unwrap();
        c
    };
    核对四种凭证范围(c);
}
pub(crate) fn 核对四种凭证范围(c: Connection) {
    let mut s = session(c);
    let start = std::time::Instant::now();
    let tab = ask(
        &mut s,
        "query",
        json!({"tabId":"全账","q":{"page":"序时账"}}),
    );
    println!("首次查询 {:?}", start.elapsed());
    let page = ask(&mut s, "page", tab.clone());
    let first = &page["rows"][0];
    let mut slow = vec![];
    for scope in ["filter", "all", "account", "party"] {
        let now = std::time::Instant::now();
        let nav = ask(
            &mut s,
            "voucherNav",
            json!({"tabId":"全账","epoch":tab["epoch"],"key":first["voucherKey"],"source":first["markKey"],"scope":scope}),
        );
        println!("{scope} {:?} 共{}张", now.elapsed(), nav["total"]);
        if now.elapsed().as_millis() >= 1000 {
            slow.push(scope);
        }
        assert_eq!(nav["index"], 0);
        assert_eq!(nav["next"]["source"], "3");
        assert_eq!(nav["total"], tab["count"].as_u64().unwrap() / 2);
    }
    assert!(slow.is_empty(), "{slow:?} 首次翻页超过一秒");
    // 在真实序时账导出报告进度后关账，等待任务返回，不用固定延时判断结果。
    let d = crate::workspace::Desk::default();
    let (job, generation) = d.export_job(&json!("CSV")).unwrap();
    let snapshot = Connection::open_with_flags(
        s.db.as_ref().unwrap().path().unwrap(),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let selection = Selection::new(
        &snapshot,
        Arc::new(q(&snapshot, json!({"page":"序时账"}))),
        &[],
        "整表",
    )
    .unwrap();
    let mut closed = false;
    let result = selection.render(&snapshot, true, |n| {
        if !closed && n > 0 {
            s.act("close", json!({}), &d)?;
            closed = true;
        }
        anyhow::ensure!(
            job.load(std::sync::atomic::Ordering::SeqCst) == generation,
            "已取消导出"
        );
        Ok(())
    });
    assert!(closed);
    assert_eq!(result.unwrap_err().to_string(), "已取消导出");
}

#[test]
fn r09_新建及重导提交同时取消全部任务并保留挂起记录() {
    use std::sync::atomic::Ordering::SeqCst;
    let d = crate::workspace::Desk::default();
    let mut s = Session::default();
    let counters =
        [json!("导出1"), json!("导出2"), Value::Null].map(|id| d.export_job(&id).unwrap());
    let path = std::path::PathBuf::from(book().path().unwrap()).with_extension("重导.auditbook");
    s.act(
        "new",
        json!({"dir":path.parent(),"name":path.file_name().unwrap().to_str()}),
        &d,
    )
    .unwrap();
    assert_eq!(
        counters.each_ref().map(|(v, n)| v.load(SeqCst) - n),
        [1, 1, 1]
    );
    let c = s.db.as_mut().unwrap();
    let mut b = crate::importer::Batch::new(c, vec![crate::checks::journal(202601, 100)]).unwrap();
    b.preview(c).unwrap();
    b.commit(c, "更新").unwrap();
    let v = db::audit::sets(c, "select v from entries where k='J'").unwrap()[0][0].clone();
    c.execute_batch("update entries set memo='原合同' where k='J'")
        .unwrap();
    db::audit::mark_details(c, "凭证", &v, Some("待复核"), Some("合同编号三")).unwrap();
    let cards = ask(&mut s, "reload", json!({"ids":[1]}));
    ask(&mut s, "preview", json!({"cards":cards}));
    s.act("commit", json!({"key":"更新","defer":true}), &d)
        .unwrap();
    assert_eq!(
        counters.each_ref().map(|(v, n)| v.load(SeqCst) - n),
        [2, 2, 2]
    );
    let pending = ask(&mut s, "pendingMarks", json!({}));
    assert_eq!(pending[0]["note"], "合同编号三");
    ask(
        &mut s,
        "restorePending",
        json!({"id":pending[0]["id"],"key":v}),
    );
    let tab = ask(
        &mut s,
        "query",
        json!({"tabId":"勾选","q":{"page":"凭证清单"}}),
    );
    let page = ask(&mut s, "page", tab);
    assert_eq!(page["rows"][0]["note"], "合同编号三");
    assert_eq!(page["rows"][0]["tag"], "待复核");
}

#[test]
fn y14_混合维度中未识别项仍可复核() {
    let c = sample();
    c.execute_batch("update entries set dims='客户:甲；原文未拆分:另一个对象',main='待核'")
        .unwrap();
    let v = db::balance::multi_dim_accounts(&c).unwrap();
    assert_eq!(v[0]["status"], "待核");
    assert_eq!(v[0]["dims"], json!(["客户"]));
}

#[test]
fn r02_多来源累计核对保留所有账页() {
    let c = book();
    c.execute_batch("insert into sources(id,file,sheet) values(1,'一月凭证','表一'),(2,'二月凭证','表二'),(3,'累计余额','余额表');
insert into entries(k,p,rawp,firstp,cover,code,dr,cr,src,line,v) values
('J',202601,'202601',202601,202601,'1001',1000001,0,1,9,'1'),
('J',202602,'202602',202602,202602,'1001',1000000,0,2,2,'2'),
('B',202602,'202602',202601,202602,'1001',2200001,0,3,5,'')").unwrap();
    db::audit::refresh(&c, &[202602].into()).unwrap();
    let page = q(&c, json!({"page":"体检","search":"账表发生核对"}))
        .page(&c, 0)
        .unwrap();
    let r = &page["rows"][0];
    let mut ids = r["bookSources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["src"].as_i64().unwrap())
        .collect::<Vec<_>>();
    ids.sort();
    assert_eq!(ids, [1, 2]);
    assert_eq!(r["rowCount"], 3);
    assert_eq!(r["refSources"][0]["file"], "累计余额");
}

#[test]
fn 批次二_整张带出不重复且多条件排除() {
    let mut c = sample();
    db::audit::mark(&mut c, "凭证", "v1").unwrap();
    db::audit::mark(&mut c, "凭证", "v2").unwrap();
    db::audit::mark(&mut c, "分录", "1").unwrap();
    assert_eq!(q(&c, json!({"page":"分录清单"})).len(), 1);
    assert_eq!(
        q(&c, json!({"page":"分录清单","includeWhole":true})).len(),
        2
    );
    assert_eq!(
        q(
            &c,
            json!({"page":"序时账","exclude":"冲","excludes":["余"]})
        )
        .len(),
        1
    );
    let mut s = session(c);
    let v = ask(
        &mut s,
        "query",
        json!({"q":{"page":"序时账","excludes":["余"]}}),
    );
    assert_eq!(
        ask(
            &mut s,
            "copyStart",
            json!({"epoch":v["epoch"],"rects":[],"mode":"整表"})
        ),
        3
    );
}

#[test]
fn 波A01_跨年主账累计及重叠月份只取一次() {
    let c = book();
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price) VALUES
        ('B',202512,'202512',202501,202512,'1002','银行存款','',0,1000000,0,1000000,1,1,'','',''),
        ('B',202601,'202601',202601,202601,'1002','银行存款','',1000000,400000,0,1400000,2,1,'','','')").unwrap();
    let check = || {
        let t = q(&c, json!({"page":"余额"}));
        assert_eq!(t.rows[0][5..10], ["0.00", "140.00", "0.00", "借", "140.00"]);
    };
    check();
    // 余额表未填写调整期覆盖说明，且没有任何调整期。
    c.execute("UPDATE entries SET cover=0 WHERE p=202512", [])
        .unwrap();
    check();
    c.execute("UPDATE entries SET cover=p WHERE p=202512", [])
        .unwrap();
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price) VALUES
        ('B',202501,'202501',202501,202501,'1002','银行存款','',0,300000,0,300000,3,1,'','',''),
        ('J',202502,'202502',202502,202502,'1002','银行存款','',0,700000,0,700000,4,1,'','','');
        INSERT INTO flows SELECT * FROM monthly").unwrap();
    check();
}

#[test]
fn 波A01_次年累计和末月月表同在时不能只取末月() {
    let c = 单张累计(202609);
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price) VALUES
        ('B',202512,'202512',202512,202512,'1002','银行存款','',0,0,0,0,2,1,'','',''),
        ('B',202609,'202609',202609,202609,'1002','银行存款','',2600000,400000,0,3000000,3,1,'','','')").unwrap();
    assert_eq!(q(&c, json!({"page":"余额"})).rows[0][6], "300.00");
    let partial = q(&c, json!({"page":"余额","from":202609,"to":202609}));
    assert_eq!(partial.rows[0][6], "40.00");
}

#[test]
fn 波A02_同年改名按当期列示且不改写历史() {
    let mut c = book();
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price) VALUES
        ('B',202501,'202501',202501,202501,'1199','银行存款','',0,0,0,0,1,1,'','',''),
        ('B',202502,'202502',202502,202502,'1199','库存商品','',0,1000000,0,1000000,2,1,'','','')").unwrap();
    for (p, name) in [(202501, "银行存款"), (202502, "库存商品")] {
        assert_eq!(
            q(&c, json!({"page":"余额","from":p,"to":p})).rows[0][1],
            name
        );
    }
    let v = crate::reports::run(&mut c, &json!({"from":202502,"to":202502})).unwrap();
    let amount = |item: &str| {
        let r = v["balance"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r[0] == item)
            .unwrap();
        r.as_array().unwrap().last().unwrap().as_str().unwrap()
    };
    assert_eq!((amount("存货"), amount("货币资金")), ("100.00", "0.00"));
}

#[test]
fn 波A02_同月两种口径名称冲突不得按名称或编码自动列报() {
    let mut c = 单张累计(202609);
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price)
        VALUES('B',202609,'202609',202609,202609,'1002','库存商品','',0,3000000,0,3000000,2,1,'','','')").unwrap();
    let v = crate::reports::run(&mut c, &json!({"from":202609,"to":202609})).unwrap();
    assert_eq!(v["pending"][0]["code"], "1002");
    assert!(v["warnings"].to_string().contains("名称冲突"));
    assert!(v["accounts"].get("1002").is_none());
}

#[test]
fn 波A02_无当期余额表且同月分录异名不得任取一个列报() {
    let mut c = book();
    辅助行(&c, "J", "", 60, 0);
    辅助行(&c, "J", "", 40, 0);
    c.execute_batch(
        "UPDATE entries SET name='库存商品' WHERE id=2;
        INSERT INTO flows SELECT * FROM monthly",
    )
    .unwrap();
    db::put(&c, db::balance::OPTION, "1").unwrap();
    let v = crate::reports::run(&mut c, &json!({"from":202601,"to":202601})).unwrap();
    assert_eq!(v["pending"][0]["code"], "1122");
    assert!(v["accounts"].get("1122").is_none());
}

#[test]
fn 波A04_体检主账联查只显示二月但滚过一月() {
    let c = book();
    辅助行(&c, "B", "", 40, 100);
    辅助行(&c, "J", "", 40, 0);
    辅助行(&c, "J", "", 10, 0);
    c.execute_batch(
        "UPDATE entries SET p=202602,rawp='202602',day='2026-02-01' WHERE id=3;
        INSERT INTO flows SELECT * FROM monthly",
    )
    .unwrap();
    let t = q(
        &c,
        json!({"page":"明细","code":"1122","from":0,"to":0,"rawPeriod":"202602"}),
    );
    assert_eq!(t.ids, [(3, Some(1500000))]);
    assert_eq!(t.dr, 100000);
    assert_eq!(t.opening, Some(1400000));
}

#[test]
fn 波A05_年度报表按摘要取累计及非数字调整期收入() {
    let c = 单张累计(202609);
    c.execute_batch(
        "UPDATE entries SET code='6001',name='主营业务收入',dr=0,cr=3000000,closing=-3000000;
        INSERT INTO entries(k,p,rawp,code,name,dr,cr,src,line,qty,unit,price) VALUES
        ('J',202501,'202501','6001','主营业务收入',0,1000000,2,1,'','',''),
        ('J',202599,'2025-A1','6001','主营业务收入',0,500000,3,1,'','','');
        INSERT INTO flows SELECT * FROM monthly",
    )
    .unwrap();
    let mut s = session(c);
    let info = ask(&mut s, "info", json!({}));
    assert_eq!(info["years"]["2025"]["adjustments"], json!(["2025-A1"]));
    for (year, hi, amount) in [(2026, 9, "300.00"), (2025, 12, "150.00")] {
        let y = &info["years"][year.to_string()];
        let lo = y["from"].as_i64().unwrap() % 100;
        let to = y["to"].as_i64().unwrap() % 100;
        assert_eq!((lo, to), (1, hi));
        let v = ask(
            &mut s,
            "reportsMultiYear",
            json!({"years":[year],"fromMonth":lo,"toMonth":to}),
        );
        let r = v["income"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r[0] == "营业收入")
            .unwrap();
        assert_eq!(r[1], amount);
    }
}

#[test]
fn 波A06_月间精确选择甲及联查均不带甲乙() {
    let c = book();
    for (ds, amount) in [("客户:甲", 100), ("客户:甲乙", 200)] {
        辅助行(&c, "H", ds, amount, 0);
        辅助行(&c, "J", ds, amount, 0);
    }
    c.execute_batch("INSERT INTO flows SELECT * FROM monthly")
        .unwrap();
    let mut args = json!({"from":202601,"to":202601,"code":"1122","aux":"客户:甲","exactAux":true});
    let rows = crate::monthly::read(&c, &args).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0][6], "100.00");
    args["page"] = json!("辅助明细");
    args["aux"] = json!("");
    args["dimFilters"] = json!([["客户", "甲"]]);
    let t = q(&c, args);
    assert_eq!((t.len(), t.dr), (1, 1000000));
}

fn 单张累计(p: i64) -> Connection {
    let c = book();
    c.execute_batch(&format!("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price)
        VALUES('B',{p},'{p}',202601,{p},'1002','银行存款','',0,3000000,0,3000000,1,1,'','','')")).unwrap();
    c
}

#[test]
fn Y01_残年摘要能取累计发生() {
    let mut s = session(单张累计(202609));
    let info = ask(&mut s, "info", json!({}));
    let y = &info["years"]["2026"];
    assert_eq!(y["from"], 202601);
    assert_eq!(y["to"], 202609);
    assert_eq!(y["cumulative"], json!([[202601, 202609]]));
    let t = q(
        s.db.as_ref().unwrap(),
        json!({"page":"余额","from":y["from"],"to":y["to"]}),
    );
    assert_eq!(t.rows[0][6], "300.00");
}
#[test]
fn Y02_全年累计与全部一致() {
    let c = 单张累计(202612);
    let all = q(&c, json!({"page":"余额"}));
    let year = q(&c, json!({"page":"余额","from":202601,"to":202612}));
    assert_eq!(year.rows[0][6], "300.00");
    assert_eq!(all.rows, year.rows);
}
#[test]
fn 首波_仅调整期与年中缺月() {
    let c = 单张累计(202609);
    c.execute_batch(
        "UPDATE entries SET firstp=p;
        INSERT INTO entries(k,p,rawp) VALUES('A',202499,'2024-AA'),('A',202607,'202607')",
    )
    .unwrap();
    let info = ask(&mut session(c), "info", json!({}));
    let years = &info["years"];
    assert_eq!(years["2024"]["from"], 202412);
    assert_eq!(years["2024"]["to"], 202412);
    assert_eq!(years["2024"]["adjustments"], json!(["2024-AA"]));
    assert!(years["2025"].is_null());
    assert_eq!(years["2026"]["missing"], json!([8]));
}

fn 辅助行(c: &Connection, k: &str, ds: &str, dr: i64, opening: i64) {
    c.execute("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,closing,dr,cr,src,line,qty,unit,price,day,v,word,no,main,party,memo,fx,ref) VALUES(?,202601,'202601',202601,202601,'1122','应收账款',?,?,?, ?,0,1,10,'','','','2026-01-02','v2','记','2','','','新增','','')", rusqlite::params![k,ds,opening*10000,(opening+dr)*10000,dr*10000]).unwrap();
}
fn 明细(c: &Connection, f: Value) -> db::query::Table {
    q(c, json!({"page":"辅助明细","dimFilters":f}))
}
#[test]
fn F01_同笔三维且不拼接() {
    let c = sample();
    辅助行(&c, "J", "客户:丙；项目:P1；部门:研发", 60, 0);
    assert_eq!(
        明细(&c, json!([["客户", "丙"], ["项目", "P1"], ["部门", ""]])).dr,
        600000
    );
    assert_eq!(明细(&c, json!([["客户", "甲"], ["项目", "P1"]])).len(), 0);
}
fn 拆分(乙: &str, n: i64) -> Connection {
    let c = sample();
    c.execute_batch("UPDATE entries SET dims='项目:P1；部门:研发',ref='' WHERE id=1")
        .unwrap();
    辅助行(&c, "A", "客户:甲", 60, 0);
    辅助行(&c, "A", 乙, n, 0);
    db::audit::link(&c, &[202601].into(), false).unwrap();
    c
}
#[test]
fn F05_核平继承() {
    let c = 拆分("客户:乙", 40);
    let t = 明细(&c, json!([["项目", "P1"]]));
    assert_eq!((t.len(), t.dr), (2, 1000000));
    assert_eq!(明细(&c, json!([["项目", "P1"], ["客户", "甲"]])).dr, 600000);
    assert_eq!(明细(&c, json!([["客户", "乙"], ["项目", "P1"]])).dr, 400000);
}
#[test]
fn F06_冲突或不平不继承() {
    for c in [拆分("客户:乙；项目:P2", 40), 拆分("客户:乙", 39)] {
        assert_eq!(明细(&c, json!([["部门", "研发"]])).len(), 0);
    }
}
#[test]
fn F07_多专栏() {
    let c = sample();
    辅助行(&c, "J", "项目#2:A", 60, 0);
    assert_eq!(明细(&c, json!([["项目", "A"]])).dr, 1000000);
    assert_eq!(明细(&c, json!([["项目#2", "A"]])).dr, 600000);
}
#[test]
fn F08_完整编码() {
    let c = sample();
    for ds in [
        "客户:001 甲；项目:P1",
        "客户:1 甲；项目:P10",
        "客户:002 甲",
        "供应商:甲",
    ] {
        辅助行(&c, "J", ds, 1, 0);
    }
    for f in [
        json!(["客户", "001 甲"]),
        json!(["项目", "P1"]),
        json!(["供应商", "甲"]),
        json!(["客户", "甲"]),
    ] {
        assert_eq!(明细(&c, json!([f])).len(), 1);
    }
}
#[test]
fn F09_按分户先滚再筛() {
    let c = sample();
    辅助行(&c, "H", "客户:甲", 160, 500);
    辅助行(&c, "H", "客户:乙", -100, 300);
    辅助行(&c, "J", "客户:甲", 60, 0);
    let t = q(
        &c,
        json!({"page":"辅助明细","include":"新增","side":"借","low":"60"}),
    );
    assert_eq!((t.dr, t.cr), (600000, 0));
    assert_eq!(t.ids[0].1, Some(6600000));
    assert_eq!(明细(&c, json!([])).ids[1].1, Some(2000000));
    assert_eq!(明细(&c, json!([["项目", "A"]])).ids[0].1, None);
}
#[test]
fn F11_目录按用途保留期初及交集() {
    let c = sample();
    辅助行(&c, "H", "客户:丙；原文未拆分:原始", 0, 100);
    let mut s = session(c);
    let a = ask(
        &mut s,
        "auxDirectory",
        json!({"q":{"page":"辅助余额"},"dim":"客户"}),
    );
    assert_eq!(a["total"], 3);
    assert!(!a["dims"].to_string().contains("未拆分"));
    let b = ask(
        &mut s,
        "auxDirectory",
        json!({"q":{"page":"辅助明细","dimFilters":[["项目","A"]]},"dim":"客户"}),
    );
    assert_eq!(b["items"], json!(["甲"]));
}

fn 项目账(c: &Connection) -> Vec<Vec<String>> {
    q(
        c,
        json!({"page":"辅助余额","dimFilters":[["项目",""]],"from":202601,"to":202601}),
    )
    .rows
}
#[test]
fn F02_客户期初不能分给项目() {
    let c = sample();
    c.execute_batch("UPDATE entries SET dr=600000 WHERE id=1")
        .unwrap();
    辅助行(&c, "J", "客户:甲；项目:B", 40, 0);
    辅助行(&c, "H", "客户:甲", 100, 500);
    for mode in ["", "1"] {
        db::put(&c, db::balance::OPTION, mode).unwrap();
        let t = q(
            &c,
            json!({"page":"辅助余额","dimFilters":[["客户","甲"],["项目","A"]]}),
        );
        assert_eq!(t.len(), 1);
        assert_eq!(&t.rows[0][5..10], ["", "60.00", "0.00", "", ""]);
        let a = q(&c, json!({"page":"辅助余额","dimFilters":[["客户","甲"]]}));
        assert_eq!(
            &a.rows[0][5..10],
            ["500.00", "100.00", "0.00", "借", "600.00"]
        );
    }
}
#[test]
fn F03_混合分户() {
    let c = sample();
    c.execute_batch("UPDATE entries SET dims='客户:乙；项目:B',dr=400000 WHERE id=2")
        .unwrap();
    辅助行(&c, "H", "客户:甲；项目:A", 100, 200);
    辅助行(&c, "H", "客户:乙", 40, 500);
    let rows = 项目账(&c);
    assert_eq!(rows.len(), 2);
    assert!(rows
        .iter()
        .any(|r| r[3].ends_with(":B") && r[6] == "40.00" && r[5].is_empty() && r[9].is_empty()));
    assert!(rows
        .iter()
        .any(|r| r[3].ends_with(":A") && r[9] == "300.00"));
    let v = db::balance::aux_children(&c, "1122", 202601, 202601, "项目").unwrap();
    assert_eq!(v["rows"][1]["dr"], "40.00");
    assert!(v["rows"][1]["closing"].is_null());
}
#[test]
fn F04_分项比分录更细且累计不拆月() {
    let c = sample();
    c.execute_batch("UPDATE entries SET dims='客户:甲' WHERE id=1")
        .unwrap();
    辅助行(&c, "H", "客户:甲；项目:A", 60, 20);
    辅助行(&c, "H", "客户:甲；项目:B", 40, 30);
    let rows = 项目账(&c);
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows.iter()
            .map(|r| crate::reports::val(&r[6]).unwrap())
            .sum::<i64>(),
        1000000
    );
    c.execute_batch("UPDATE entries SET p=202602,rawp='202602',cover=202602 WHERE k='H'")
        .unwrap();
    let t = q(
        &c,
        json!({"page":"辅助余额","from":202602,"to":202602,"dimFilters":[["项目","A"]]}),
    );
    assert_eq!(t.len(), 1);
    assert_eq!(t.rows[0][6], "");
    assert_eq!(t.rows[0][9], "80.00");
}
#[test]
fn F10_同科目分借贷和不完整合计() {
    let c = sample();
    辅助行(&c, "H", "客户:甲；项目:A", 100, 0);
    辅助行(&c, "H", "客户:乙；项目:A", -80, 0);
    辅助行(&c, "H", "客户:丙；项目:A", 0, 30);
    辅助行(&c, "H", "客户:丁；项目:A", 0, 0);
    c.execute_batch("UPDATE entries SET opening=NULL,closing=NULL,dr=NULL,cr=NULL WHERE dims LIKE '客户:丁%';UPDATE entries SET dims='' WHERE k='J'").unwrap();
    db::put(&c, db::balance::OPTION, "").unwrap();
    let v = ask(
        &mut session(c),
        "partyCrossSummary",
        json!({"q":{"page":"跨科目汇总","from":202601,"to":202601,"code":"2202","crossDim":"项目","dimFilters":[["项目","A"]]}}),
    );
    assert_eq!(v["rows"].as_array().unwrap().len(), 1);
    assert_eq!(v["totals"]["closingDr"], "130.00");
    assert_eq!(v["totals"]["closingCr"], "80.00");
    assert_eq!(v["openingComplete"], false);
    assert_eq!(v["closingComplete"], false);
    assert_eq!(v["flowComplete"], false);
}
#[test]
fn F10_跨年首末和上下级() {
    let c = book();
    for d in ["客户:甲；项目:A", "客户:甲；项目:B"] {
        辅助行(&c, "H", d, 10, 50);
    }
    c.execute_batch("UPDATE entries SET code='112201' WHERE id=2;INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,closing,dr,cr,src,line,qty,unit,price) SELECT k,202501,'202501',202501,202501,code,name,dims,200000,500000,300000,0,src,line,qty,unit,price FROM entries").unwrap();
    let v = ask(
        &mut session(c),
        "partyCrossSummary",
        json!({"party":"甲","from":202501,"to":202601}),
    );
    assert_eq!(v["totals"]["openingDr"], "20.00");
    assert_eq!(v["totals"]["dr"], "40.00");
    assert_eq!(v["totals"]["closingDr"], "60.00");
}

#[test]
fn F03_项目展开不能把已归属的发生额再列入未指定() {
    let c = sample();
    c.execute_batch("UPDATE entries SET dr=0 WHERE id=3")
        .unwrap();
    辅助行(&c, "H", "客户:甲", 100, 500);
    let v = db::balance::aux_children(&c, "1122", 202601, 202601, "项目").unwrap();
    assert_eq!(v["rows"][0]["dr"], "100.00");
    assert_eq!(v["unassigned"]["dr"], "-100.00");
}
#[test]
fn F04_已核平客户合计与多项目明细只计一次() {
    let c = book();
    辅助行(&c, "H", "客户:甲", 100, 50);
    辅助行(&c, "H", "客户:甲；项目:A", 60, 20);
    辅助行(&c, "H", "客户:甲；项目:B", 40, 30);
    let v = ask(
        &mut session(c),
        "partyCrossSummary",
        json!({"party":"甲","from":202601,"to":202601}),
    );
    assert_eq!(v["totalDr"], "150.00");
    assert_eq!(v["totals"]["dr"], "100.00");
}
#[test]
fn F10_跨年完整累计期间不能漏算() {
    let c = book();
    辅助行(&c, "H", "客户:甲", 100, 50);
    辅助行(&c, "H", "客户:甲；项目:A", 40, 150);
    c.execute_batch("UPDATE entries SET p=202512,rawp='202512',firstp=202501,cover=202512 WHERE id=1;UPDATE entries SET dims='客户:甲',p=202609,rawp='202609',cover=202609 WHERE id=2").unwrap();
    let v = ask(
        &mut session(c),
        "partyCrossSummary",
        json!({"party":"甲","from":202501,"to":202609}),
    );
    assert_eq!(v["totals"]["dr"], "140.00");
    assert_eq!(v["totals"]["openingDr"], "50.00");
    assert_eq!(v["totals"]["closingDr"], "190.00");
}
#[test]
fn F11_切年后目录翻页和缓存失效() {
    let c = sample();
    辅助行(&c, "H", "客户:期初", 0, 20);
    c.execute_batch("UPDATE entries SET p=202602,rawp='202602' WHERE k='J';UPDATE entries SET cover=-1 WHERE id=4").unwrap();
    let mut s = session(c);
    let a = json!({"q":{"page":"辅助余额","from":202601,"to":202601},"dim":"客户"});
    assert_eq!(ask(&mut s, "auxDirectory", a.clone())["total"], 0);
    s.db.as_ref()
        .unwrap()
        .execute_batch("UPDATE entries SET cover=202601 WHERE id=4")
        .unwrap();
    ask(&mut s, "config", json!({"estimate":false}));
    assert_eq!(ask(&mut s, "auxDirectory", a)["items"], json!(["期初"]));
}
#[test]
fn F09_仅按科目提供余额不能按部门推算() {
    let c = sample();
    辅助行(&c, "B", "", 100, 500);
    c.execute_batch("UPDATE entries SET dims='部门:研发' WHERE id=1")
        .unwrap();
    let t = 明细(&c, json!([["部门", "研发"]]));
    assert_eq!(t.ids, vec![(1, None)]);
    let b = q(
        &c,
        json!({"page":"辅助余额","dimFilters":[["部门","研发"]]}),
    );
    assert_eq!(&b.rows[0][5..10], ["", "100.00", "0.00", "", ""]);
}
#[test]
fn F11_选区复制和整表保留多维() {
    let c = sample();
    辅助行(&c, "J", "客户:乙；项目:A", 40, 0);
    辅助行(&c, "J", "客户:甲；项目:B", 60, 0);
    let mut s = session(c);
    let a = ask(
        &mut s,
        "query",
        json!({"q":{"page":"辅助明细","dimFilters":[["项目","A"],["客户","甲"]]}}),
    );
    assert_eq!(a["count"], 1);
    for mode in ["选区", "整表"] {
        let args = json!({"epoch":a["epoch"],"rects":[[0,5,0,6]],"mode":mode});
        assert_eq!(ask(&mut s, "copyStart", args), 1);
        let line = ask(&mut s, "copyChunk", json!({"epoch":a["epoch"],"index":0}));
        assert!(line.as_str().unwrap().contains("客户:甲；项目:A"));
        assert!(!line.as_str().unwrap().contains("乙"));
    }
}

#[test]
fn F11_目录和明细继承条件一致且原文可查() {
    let c = 拆分("客户:乙", 40);
    let mut s = session(c);
    let a = ask(
        &mut s,
        "auxDirectory",
        json!({"q":{"page":"辅助明细","dimFilters":[["项目","P1"]]},"dim":"客户"}),
    );
    assert_eq!(a["total"], 2);
    let c = s.db.as_ref().unwrap();
    c.execute_batch("UPDATE entries SET dims='客户:甲；未拆分:备注:原样' WHERE id=4")
        .unwrap();
    let t = 明细(c, json!([["项目", "P1"], ["@party", "甲"]]));
    assert_eq!(t.dr, 600000);
    let page = t.page(c, 0).unwrap();
    assert_eq!(
        page["rows"][0]["auxiliary"],
        "客户:甲；未拆分:备注:原样；项目:P1；部门:研发"
    );
    assert!(page["rows"][0]["cells"][5]
        .as_str()
        .unwrap()
        .contains("备注:原样"));
}
#[test]
fn F03_缺失期初不应掩盖明确期末() {
    let c = sample();
    辅助行(&c, "H", "客户:甲；项目:A", 100, 100);
    c.execute_batch("UPDATE entries SET opening=NULL WHERE k='H'")
        .unwrap();
    let v = ask(
        &mut session(c),
        "partyCrossSummary",
        json!({"q":{"crossDim":"项目","dimFilters":[["项目","A"]]}}),
    );
    assert_eq!(v["openingComplete"], false);
    assert_eq!(v["closingComplete"], true);
    assert_eq!(v["flowComplete"], true);
    assert_eq!(v["totals"]["closingDr"], "200.00");
}
#[test]
fn F09_跨年每年重取期初() {
    let c = sample();
    辅助行(&c, "H", "客户:甲", 100, 400);
    辅助行(&c, "J", "客户:甲", 20, 0);
    辅助行(&c, "H", "客户:甲", 20, 800);
    c.execute_batch("UPDATE entries SET p=202701,firstp=202701,cover=202701,rawp='202701',day='2027-01-02' WHERE id>=5").unwrap();
    let t = 明细(&c, json!([["客户", "甲"]]));
    assert_eq!(t.ids, [(1, Some(5000000)), (5, Some(8200000))]);
}

#[test]
fn F09_单期联查沿用原账前序余额() {
    let c = sample();
    辅助行(&c, "H", "客户:甲", 100, 500);
    辅助行(&c, "J", "客户:甲", 60, 0);
    c.execute_batch("UPDATE entries SET p=202602,rawp='202602',day='2026-02-01' WHERE id=5;INSERT INTO flows SELECT * FROM monthly WHERE p=202602").unwrap();
    let v = q(
        &c,
        json!({"page":"辅助明细","rawPeriod":"202602","dimFilters":[["客户","甲"]]}),
    );
    assert_eq!(v.ids, [(5, Some(6600000))]);
}
#[test]
fn F02_缺少分户月份不虚构余额或发生额() {
    let c = sample();
    辅助行(&c, "H", "客户:甲", 100, 500);
    let t = q(
        &c,
        json!({"page":"辅助余额","from":202602,"to":202602,"dimFilters":[["项目","A"]]}),
    );
    assert!(t.rows.is_empty() || t.rows.iter().all(|r| r[6].is_empty() && r[9].is_empty()));
}
#[test]
fn F10_跨年同名分户部分年份无发生额证据() {
    let c = book();
    辅助行(&c, "H", "客户:甲", 60, 80);
    辅助行(&c, "H", "客户:甲", 0, 80);
    c.execute_batch("UPDATE entries SET p=202512,rawp='202512',firstp=202512,cover=202512,dr=NULL,cr=NULL WHERE id=2").unwrap();
    let v = ask(
        &mut session(c),
        "partyCrossSummary",
        json!({"party":"甲","from":202512,"to":202601}),
    );
    assert_eq!(v["totals"]["dr"], "60.00");
    assert_eq!(v["flowComplete"], false);
}

#[test]
fn F11_切至无匹配年度不显示历史推算行() {
    let c = sample();
    辅助行(&c, "J", "客户:丙；项目:B", 60, 0);
    c.execute_batch("UPDATE entries SET p=202701,rawp='202701' WHERE id=4")
        .unwrap();
    let t = q(
        &c,
        json!({"page":"辅助余额","from":202701,"to":202701,"dimFilters":[["项目","A"]]}),
    );
    assert_eq!(t.len(), 0);
}
#[test]
fn F02_辅助余额明示依据缺失() {
    let c = sample();
    辅助行(&c, "H", "客户:甲", 100, 500);
    let t = q(&c, json!({"page":"辅助余额","dimFilters":[["项目","A"]]}));
    assert!(t.note.contains("余额依据"));
}
#[test]
fn F11_切换期间继续提供有效期初() {
    let c = sample();
    辅助行(&c, "H", "客户:期初", 0, 100);
    let a = ask(
        &mut session(c),
        "auxDirectory",
        json!({"q":{"page":"辅助余额","from":202602,"to":202602},"dim":"客户"}),
    );
    assert_eq!(a["items"], json!(["期初"]));
}

#[test]
fn F04_跨年分项累计已覆盖凭证不能重计() {
    let c = book();
    辅助行(&c, "H", "客户:甲；项目:A", 60, 0);
    辅助行(&c, "H", "客户:甲；项目:B", 40, 0);
    辅助行(&c, "J", "客户:甲", 100, 0);
    c.execute_batch("UPDATE entries SET p=202602,rawp='202602',cover=202602 WHERE k='H'")
        .unwrap();
    let a = ask(
        &mut session(c),
        "partyCrossSummary",
        json!({"party":"甲","from":202512,"to":202602}),
    );
    assert_eq!(a["totals"]["dr"], "100.00");
}
#[test]
fn F10_只在末年出现的分户不能虚构首年余额() {
    let c = sample();
    辅助行(&c, "H", "客户:甲；项目:A", 100, 80);
    let a = ask(
        &mut session(c),
        "partyCrossSummary",
        json!({"party":"甲","from":202501,"to":202601}),
    );
    assert!(a["totals"]["openingDr"].is_null());
    assert_eq!(a["openingComplete"], false);
    assert_eq!(a["totals"]["closingDr"], "180.00");
}

#[test]
fn 三波_月度毛利率变动取正式两期来源() {
    let mut s = session(income());
    let v = ask(
        &mut s,
        "finance",
        json!({"tabId":"月度","kind":1,"from":202501,"to":202512,"mode":"同比分析"}),
    );
    let m = &v["options"]["annual"][1]["months"][0];
    assert_eq!(m["marginPp"], 10.);
    assert!(m["nodes"][4].is_number());
    for (i, periods) in [
        (0, vec![202501]),
        (2, vec![202501]),
        (4, vec![202401, 202501]),
    ] {
        let e = ask(
            &mut s,
            "explain",
            json!({"tabId":"月度","ticket":v["ticket"],"index":m["nodes"][i]}),
        );
        let mut actual = e["sources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["from"].as_i64().unwrap())
            .collect::<Vec<_>>();
        actual.sort();
        actual.dedup();
        assert_eq!(actual, periods);
    }
}
#[test]
fn 三波_历史独立排名与末期名单不可混用() {
    let v = ask(
        &mut session(income()),
        "finance",
        json!({"kind":7,"from":202501,"to":202501,"rank":"借方发生","rankMode":"per_year"}),
    );
    assert_eq!(v["options"]["concentration"][0], json!([0., 0.]));
    assert_eq!(
        v["options"]["rankings"][0]["concentration"],
        json!([1., 1.])
    );
}

fn 二轮累计() -> Connection {
    let c = book();
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price) VALUES
        ('B',202512,'202512',202501,0,'1002','银行存款','',0,1000000,0,1000000,1,1,'10','件',''),
        ('B',202601,'202601',202601,0,'1002','银行存款','',1000000,400000,0,1400000,2,1,'4','件',''),
        ('J',202513,'202513',202513,0,'6602','管理费用','',0,200000,0,0,3,1,'','','');
        INSERT INTO flows SELECT * FROM monthly").unwrap();
    c
}

#[test]
fn 二轮01_跨年按科目判定调整期() {
    let c = 二轮累计();
    let check = || q(&c, json!({"page":"余额","code":"1002"})).rows.remove(0);
    assert_eq!(check()[5..10], ["0.00", "140.00", "0.00", "借", "140.00"]);
    for code in ["10020", "100201", "1002"] {
        c.execute("UPDATE flows SET code=?", [code]).unwrap();
        let row = check();
        if code == "10020" {
            assert_eq!(row[6], "140.00");
        } else {
            assert!(row[6].is_empty() && row[13].contains("待核"));
        }
    }
}

#[test]
fn 二轮数量_同单位累计且不混算() {
    let c = 二轮累计();
    c.execute("UPDATE entries SET cover=p WHERE p=202512", [])
        .unwrap();
    let check = || q(&c, json!({"page":"余额","code":"1002"})).rows.remove(0);
    assert_eq!(check()[10..12], ["14", "件"]);
    c.execute("UPDATE entries SET unit='箱' WHERE p=202512", [])
        .unwrap();
    assert_eq!(check()[10], "");
    c.execute("UPDATE entries SET unit='件',qty='' WHERE p=202512", [])
        .unwrap();
    assert_eq!(check()[10], "");
}

#[test]
fn 二轮02_年初与期末分别映射() {
    let mut c = book();
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price) VALUES
        ('B',202501,'202501',202501,0,'1199','银行存款','',1000000,0,1000000,0,1,1,'','',''),
        ('B',202502,'202502',202502,0,'1199','库存商品','',0,2000000,0,2000000,2,1,'','','')").unwrap();
    let r = crate::reports::run(&mut c, &json!({"from":202501,"to":202502})).unwrap();
    for (name, start, end) in [("货币资金", "100.00", "0.00"), ("存货", "0.00", "200.00")] {
        let row = r["balance"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x[0] == name)
            .unwrap();
        assert_eq!(row, &json!([name, start, end]));
    }
}

#[test]
fn 二轮03_体检用二月期初且缺月不能滚算() {
    let c = book();
    辅助行(&c, "B", "", 40, 100);
    辅助行(&c, "B", "", 10, 140);
    辅助行(&c, "J", "", 10, 0);
    c.execute_batch("UPDATE entries SET p=202602,firstp=202602,cover=202602,rawp='202602',day='2026-02-01',closing=1490000 WHERE id>1;
        INSERT INTO flows SELECT * FROM monthly").unwrap();
    let check = || {
        q(
            &c,
            json!({"page":"明细","from":0,"to":0,"code":"1122","rawPeriod":"202602"}),
        )
    };
    let t = check();
    assert_eq!(t.opening, Some(1400000));
    assert_eq!(t.ids, [(3, Some(1500000))]);
    c.execute("UPDATE entries SET cover=-1 WHERE id=2", [])
        .unwrap();
    let t = check();
    assert!(t.opening.is_none() && t.ids == [(3, None)] && !t.note.is_empty());
    辅助行(&c, "J", "", 40, 0);
    c.execute_batch("UPDATE entries SET code='6602' WHERE id=4;INSERT INTO flows SELECT * FROM monthly WHERE p=202601").unwrap();
    let t = check();
    assert!(t.opening.is_none() && t.ids == [(3, None)] && !t.note.is_empty());
}

#[test]
fn 二轮04_单维整组联查不带多维() {
    let c = book();
    辅助行(&c, "J", "客户:甲", 100, 0);
    辅助行(&c, "J", "客户:甲；项目:乙", 200, 0);
    c.execute_batch("INSERT INTO flows SELECT * FROM monthly")
        .unwrap();
    let a = json!({"page":"辅助明细","code":"1122","from":202601,"to":202601,"aux":"客户:甲","exactAux":true});
    let m = crate::monthly::read(&c, &a).unwrap();
    assert_eq!(m.as_array().unwrap().len(), 1);
    assert_eq!(m[0][6], "100.00");
    assert_eq!(q(&c, a).dr, 1000000);
}

#[test]
fn 二轮05_月间同文不同键() {
    let c = book();
    辅助行(&c, "J", "客户:甲\u{e000}1项目:乙", 100, 0);
    辅助行(&c, "J", "客户:甲；项目:乙", 200, 0);
    c.execute_batch("UPDATE entries SET p=202602,rawp='202602' WHERE id=2; INSERT INTO flows SELECT * FROM monthly").unwrap();
    let a = json!({"page":"辅助明细","code":"1122","from":202601,"to":202602,"aux":"客户:甲；项目:乙","exactAux":true,"mode":"continuous"});
    let m = crate::monthly::read(&c, &a).unwrap();
    assert_eq!(m["matrix"].as_array().unwrap().len(), 1);
    assert!(m["matrix"][0][0].is_null() || m["matrix"][0][0][6] == "");
    assert_eq!(m["matrix"][0][1][6], "200.00");
    assert_eq!(m["matrix"][0][1][12], a["aux"]);
    assert_eq!(q(&c, a).dr, 2000000);
}

#[test]
fn 二轮02_期初采用本月原表且年初冲突列待核() {
    let mut c = book();
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price) VALUES
        ('B',202501,'202501',202501,0,'1199','银行存款','',1000000,0,0,1000000,1,1,'','',''),
        ('B',202502,'202502',202502,0,'1199','库存商品','',1000000,1000000,0,2000000,2,1,'','','')").unwrap();
    let r =
        crate::reports::run(&mut c, &json!({"from":202502,"to":202502,"readOnly":true})).unwrap();
    assert_eq!(r["openingTrace"][0]["item"], "存货");
    assert_eq!(r["openingTrace"][0]["amount"], "100.00");
    c.execute_batch("UPDATE entries SET p=202503,firstp=202503,rawp='202503' WHERE id=2;
        UPDATE entries SET p=202502,rawp='202502' WHERE id=1;
        INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price)
        VALUES('B',202502,'202502',202502,0,'1199','固定资产','',1000000,0,0,1000000,3,1,'','','')").unwrap();
    let r = crate::reports::run(&mut c, &json!({"from":202501,"to":202503})).unwrap();
    assert!(r["pending"]
        .as_array()
        .unwrap()
        .iter()
        .any(|x| x["code"] == "1199"));
}

#[test]
fn 五轮01_精确查辅助上级同一调整只取一次() {
    let c = 二轮累计();
    c.execute_batch(
        "DELETE FROM flows; UPDATE entries SET k='H',firstp=p,code='1002',dims='客户:甲';
        UPDATE entries SET code='100201',dims='客户:甲；项目:A' WHERE p=202513;
        INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,dr,cr,src,line)
        VALUES('J',202513,'202513',202513,202513,'100201','分户','客户:甲；项目:A',200000,0,4,1);
        INSERT INTO flows SELECT * FROM monthly",
    )
    .unwrap();
    let row = || {
        q(
            &c,
            json!({"page":"辅助余额","code":"1002","exactCode":true}),
        )
        .rows
        .remove(0)
    };
    assert_eq!(row()[6], "");
    db::audit::refresh(&c, &[202512].into()).unwrap();
    let issues = db::query::audit_page(&c, &json!({"auditItem":"调整期覆盖"})).unwrap();
    assert_eq!(issues["rows"][0]["adjustDr"], 200000);
    c.execute_batch("UPDATE entries SET dims='客户:甲' WHERE k='H' AND p=202513")
        .unwrap();
    db::audit::refresh(&c, &[202512].into()).unwrap();
    let issues = db::query::audit_page(&c, &json!({"auditItem":"调整期覆盖"})).unwrap();
    assert_eq!(issues["rows"][0]["adjustDr"], 200000);
    c.execute_batch("UPDATE entries SET code='10020' WHERE p=202513")
        .unwrap();
    assert_eq!(row()[6], "140.00");
}

#[test]
fn 五轮01_独立调整余额表也必须核对覆盖() {
    for (kind, page, ds) in [("B", "余额", ""), ("H", "辅助余额", "客户:甲")] {
        let c = 二轮累计();
        c.execute_batch(
            "DELETE FROM flows; UPDATE entries SET firstp=p,code='1002',closing=dr WHERE p<>202601",
        )
        .unwrap();
        c.execute("UPDATE entries SET k=?,dims=?", [kind, ds])
            .unwrap();
        let row = || q(&c, json!({"page":page,"code":"1002"})).rows.remove(0);
        assert_eq!(&row()[6..8], ["", ""]);
        assert!(row()[13].contains("调整期覆盖待核"));
        db::audit::refresh(&c, &[202512].into()).unwrap();
        let issues = db::query::audit_page(&c, &json!({"auditItem":"调整期覆盖"})).unwrap();
        assert_eq!(issues["rows"][0]["adjustDr"], 200000);
        c.execute_batch("UPDATE entries SET cover=202513 WHERE p=202512")
            .unwrap();
        assert_eq!(row()[6], "140.00");
        c.execute_batch(
            "UPDATE entries SET cover=0 WHERE p=202512;
            UPDATE entries SET code='100201' WHERE p=202513",
        )
        .unwrap();
        assert_eq!(row()[6], "");
        c.execute_batch("UPDATE entries SET cover=-1 WHERE p=202513")
            .unwrap();
        assert_eq!(row()[6], "140.00");
    }
}

fn 五轮分户(跨年: bool) -> Connection {
    let c = book();
    let key = "客户:甲；项目:A";
    for (ds, n, opening) in [("客户:甲", 100, 0), (key, 200, -100)] {
        辅助行(&c, "H", ds, n, opening);
        辅助行(&c, "J", key, n, 0);
        辅助行(&c, "B", "", n, opening);
    }
    let (a, b) = if 跨年 {
        (202512, 202601)
    } else {
        (202501, 202502)
    };
    c.execute_batch(&format!(
        "UPDATE entries SET p=CASE WHEN id<=3 THEN {a} ELSE {b} END,cr=dr,closing=opening-dr,dr=0;
        UPDATE entries SET firstp=p,cover=p,rawp=p,day=substr(p,1,4)||'-'||substr(p,5,2)||'-01';
        INSERT INTO flows SELECT * FROM monthly"
    ))
    .unwrap();
    c
}

#[test]
fn 五轮04_科目展开原始组合保留年度并精确联查() {
    let c = 五轮分户(true);
    let v = db::balance::aux_children(&c, "1122", 202512, 202601, "原始组合").unwrap();
    let key = "客户:甲；项目:A";
    for (i, year, n) in [(0, 2025, 100), (1, 2026, 200)] {
        let row = &v["rows"][i];
        assert_eq!(row["cr"], format!("{n}.00"));
        assert_eq!(row["auxPeriodKeys"], json!([[year, key]]));
        assert_eq!(row["auxKeys"], json!([key]));
        let t = q(
            &c,
            json!({"page":"辅助明细","code":"1122","exactCode":true,"aux":key,"exactAux":true,"auxPeriodKeys":row["auxPeriodKeys"],"side":"贷"}),
        );
        assert_eq!((t.len(), t.cr), (1, n * 10000));
    }
}

#[test]
fn 五轮05_同年按月更换分户层级发生额只计一次() {
    let c = 五轮分户(false);
    let t = q(
        &c,
        json!({"page":"辅助余额","from":202501,"to":202502,"code":"1122"}),
    );
    assert_eq!(
        t.rows
            .iter()
            .map(|r| (r[3].as_str(), r[7].as_str()))
            .collect::<Vec<_>>(),
        [("客户:甲", "100.00"), ("客户:甲；项目:A", "200.00")]
    );
    assert_eq!(
        t.rows
            .iter()
            .map(|r| crate::reports::val(&r[7]).unwrap())
            .sum::<i64>(),
        3000000
    );
    let page = t.page(&c, 0).unwrap();
    for (i, n) in [(0, 100), (1, 200)] {
        let args = json!({"page":"辅助明细","code":"1122","from":202501,"to":202502,"auxPeriodKeys":page["rows"][i]["auxPeriodKeys"]});
        let detail = q(&c, args);
        assert_eq!((detail.len(), detail.cr), (1, n * 10000));
    }
}

#[test]
fn 五轮08_逐笔冲突先统一十二月调整覆盖() {
    let c = book();
    for (k, n) in [("B", 100), ("B", 120), ("J", 100), ("J", 20)] {
        辅助行(&c, k, "", n, 0);
    }
    c.execute_batch("UPDATE entries SET p=CASE WHEN id=4 THEN 202513 ELSE 202512 END,code='1002',day='2025-12-31';
        UPDATE entries SET firstp=CASE WHEN id=2 THEN 202501 ELSE p END,rawp=p,cover=CASE WHEN id=2 THEN 202513 ELSE p END;
        INSERT INTO flows SELECT * FROM monthly").unwrap();
    let check = || {
        q(
            &c,
            json!({"page":"明细","code":"1002","exactCode":true,"rawPeriod":"202512"}),
        )
    };
    assert_eq!(check().ids, [(3, Some(1000000))]);
    c.execute_batch("UPDATE entries SET cover=p,included='[\"202513\"]' WHERE id=2")
        .unwrap();
    assert_eq!(check().ids, [(3, Some(1000000))]);
    c.execute_batch("UPDATE entries SET closing=1000000 WHERE id=2")
        .unwrap();
    assert!(check().note.contains("冲突"));
    c.execute_batch("UPDATE entries SET closing=1210000 WHERE id=2")
        .unwrap();
    assert!(check().note.contains("冲突"));
    assert_eq!(check().ids, [(3, None)]);
}

#[test]
fn 四轮01_十二月月表覆盖未知不得跨年叠加调整() {
    let c = 二轮累计();
    c.execute_batch(
        "UPDATE entries SET firstp=p WHERE p=202512;
        UPDATE entries SET code='1002' WHERE p=202513;
        INSERT INTO entries(k,p,rawp,code,name,dr,cr,src,line)
        VALUES('J',202512,'202512','1002','银行存款',800000,0,1,2);
        DELETE FROM flows; INSERT INTO flows SELECT * FROM monthly",
    )
    .unwrap();
    for code in ["1002", "100201"] {
        c.execute("UPDATE flows SET code=? WHERE p=202513", [code])
            .unwrap();
        let row = q(&c, json!({"page":"余额","code":"1002"})).rows.remove(0);
        assert_eq!(&row[6..8], ["", ""]);
        assert!(row[13].contains("调整期覆盖待核"));
    }
    c.execute_batch(
        "UPDATE entries SET k='H',dims='客户:甲' WHERE k='B';
        UPDATE entries SET dims='客户:甲；项目:A' WHERE k='J'",
    )
    .unwrap();
    let row = q(&c, json!({"page":"辅助余额","code":"1002"}))
        .rows
        .remove(0);
    assert_eq!(&row[6..8], ["", ""]);
    assert!(row[13].contains("调整期覆盖待核"));
}

#[test]
fn 四轮04_月表与累计表同一截止日冲突禁止滚算() {
    let c = book();
    辅助行(&c, "B", "", 30, 100);
    辅助行(&c, "B", "", 20, 160);
    for n in [10, 20, 10] {
        辅助行(&c, "J", "", n, 0);
    }
    c.execute_batch(
        "UPDATE entries SET p=CASE WHEN k='B' THEN 202602 ELSE 202598+id END,code='1002';
        UPDATE entries SET rawp=p,cover=p,firstp=CASE WHEN id=1 THEN 202601 ELSE p END;
        INSERT INTO flows SELECT * FROM monthly",
    )
    .unwrap();
    let check = || {
        q(
            &c,
            json!({"page":"明细","rawPeriod":"202603","code":"1002","exactCode":true}),
        )
    };
    let t = check();
    assert_eq!((t.opening, t.ids), (None, vec![(5, None)]));
    assert!(t.note.contains("冲突") && t.note.contains("待核"));
    let month = q(
        &c,
        json!({"page":"明细","from":202603,"to":202603,"code":"1002","exactCode":true}),
    );
    assert_eq!((month.opening, month.ids), (None, vec![(5, None)]));
    assert!(month.note.contains("冲突"));
    c.execute_batch("UPDATE entries SET opening=1100000,closing=1300000 WHERE id=2")
        .unwrap();
    assert_eq!(check().ids, [(5, Some(1400000))]);
}

#[test]
fn 四轮06_跨年同键改分户后逐行联查不串年() {
    let c = book();
    let key = "客户:甲；项目:A";
    for (ds, n) in [("客户:甲", 100), (key, 200)] {
        辅助行(&c, "H", ds, n, 0);
        辅助行(&c, "J", key, n, 0);
    }
    c.execute_batch("UPDATE entries SET p=202512,firstp=202512,cover=202512,rawp='202512',day='2025-12-01' WHERE id<=2;
        UPDATE entries SET cr=dr,closing=-dr,dr=0; INSERT INTO flows SELECT * FROM monthly").unwrap();
    let t = q(&c, json!({"page":"辅助余额","code":"1122"}));
    assert_eq!(t.len(), 2);
    let page = t.page(&c, 0).unwrap();
    for (i, year, amt, id) in [(0, 2025, "100.00", 2), (1, 2026, "200.00", 4)] {
        assert_eq!(t.rows[i][7], amt);
        let row = &page["rows"][i];
        let mut args = json!({"page":"辅助明细","code":"1122","exactCode":true,"exactAux":true,"aux":key,"auxKeys":row["auxKeys"]});
        if !row["auxPeriodKeys"].is_null() {
            args["auxPeriodKeys"] = row["auxPeriodKeys"].clone();
        }
        let detail = q(&c, args);
        assert_eq!((detail.len(), detail.cr), (1, (i as i128 + 1) * 1000000));
        assert_eq!(detail.ids[0].0, id);
        assert_eq!(row["auxPeriodKeys"], json!([[year, key]]));
    }
}

#[test]
fn 三轮01_十二月同时有普通凭证和已含调整的月表() {
    let c = 二轮累计();
    c.execute_batch(
        "UPDATE entries SET firstp=p,cover=202513 WHERE p=202512;
        UPDATE entries SET code='1002' WHERE p=202513;
        INSERT INTO entries(k,p,rawp,code,name,dr,cr,src,line,qty,unit)
        VALUES('J',202512,'202512','1002','银行存款',800000,0,1,2,'8','件');
        DELETE FROM flows;INSERT INTO flows SELECT * FROM monthly",
    )
    .unwrap();
    let row = || q(&c, json!({"page":"余额","code":"1002"})).rows.remove(0);
    assert_eq!(row()[6], "140.00");
    c.execute_batch("UPDATE entries SET cover=p,included='[\"202513\"]' WHERE k='B' AND p=202512")
        .unwrap();
    assert_eq!(row()[6], "140.00");
    c.execute_batch("UPDATE entries SET included='[]'").unwrap();
    assert_eq!(row()[6], "160.00");
}

#[test]
fn 三轮02_独立五位编码和真正下级交错() {
    let c = 二轮累计();
    c.execute_batch("UPDATE flows SET code='10020'").unwrap();
    let all = || q(&c, json!({"page":"余额","level":9})).info()["fullTotals"].clone();
    assert_eq!(all()["dr"], "160.00");
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,opening,dr,cr,closing,src,line,qty,unit,price)
        VALUES('B',202512,'202512',202501,202512,'100201','分户',0,1000000,0,1000000,1,2,'10','件','')").unwrap();
    assert_eq!(all()["dr"], "160.00");
}

#[test]
fn 三轮02_体检精确期初排除独立编码和真实下级() {
    let c = book();
    for k in ["B", "J"] {
        辅助行(&c, k, "", 10, 140);
    }
    辅助行(&c, "B", "", 0, 500);
    c.execute_batch("UPDATE entries SET p=202602,firstp=202602,cover=202602,rawp='202602',code=CASE WHEN id=3 THEN '10020' ELSE '1002' END;
        UPDATE entries SET closing=1490000 WHERE id=1; INSERT INTO flows SELECT * FROM monthly").unwrap();
    let check = |exact| {
        q(
            &c,
            json!({"page":"明细","rawPeriod":"202602","code":"1002","exactCode":exact}),
        )
    };
    for exact in [true, false] {
        let t = check(exact);
        assert_eq!(t.opening, Some(1400000));
        assert_eq!(t.ids, [(2, Some(1500000))]);
    }
    c.execute_batch("UPDATE entries SET code='100201' WHERE id=3")
        .unwrap();
    assert_eq!(check(true).opening, Some(1400000));
}

#[test]
fn 三轮03_累计发生与期末都核平才能滚算() {
    let c = book();
    辅助行(&c, "B", "", 40, 100);
    for n in [10, 20, 10] {
        辅助行(&c, "J", "", n, 0);
    }
    c.execute_batch(
        "UPDATE entries SET p=CASE WHEN id=1 THEN 202602 ELSE 202599+id END,code='1002';
        UPDATE entries SET rawp=p,cover=p; INSERT INTO flows SELECT * FROM monthly",
    )
    .unwrap();
    let check = || {
        q(
            &c,
            json!({"page":"明细","rawPeriod":"202603","code":"1002","exactCode":true}),
        )
    };
    let t = check();
    assert_eq!(t.opening, None);
    assert!(t.ids == [(4, None)] && t.note.contains("账表"));
    c.execute_batch("UPDATE entries SET dr=300000 WHERE id=1")
        .unwrap();
    assert_eq!(check().opening, None);
    c.execute_batch("UPDATE entries SET closing=1300000 WHERE id=1")
        .unwrap();
    assert_eq!(check().ids, [(4, Some(1400000))]);
}

#[test]
fn 三轮次01_有金额无数量不得报残缺累计() {
    let c = 二轮累计();
    c.execute_batch(
        "UPDATE entries SET k='J',qty=NULL WHERE p=202601;
        INSERT INTO flows SELECT * FROM monthly WHERE p=202601",
    )
    .unwrap();
    let row = || q(&c, json!({"page":"余额","code":"1002"})).rows.remove(0);
    assert_eq!(row()[6], "140.00");
    assert_eq!(row()[10], "");
    c.execute_batch(
        "INSERT INTO entries(k,p,rawp,code,name,dr,src,line,qty,unit)
        VALUES('J',202601,'202601','1002','银行存款',10000,2,2,'1','件');
        INSERT OR REPLACE INTO flows SELECT * FROM monthly WHERE p=202601",
    )
    .unwrap();
    assert_eq!(row()[10], "");
    c.execute_batch(
        "UPDATE entries SET qty='0' WHERE qty IS NULL;
        INSERT OR REPLACE INTO flows SELECT * FROM monthly WHERE p=202601",
    )
    .unwrap();
    assert_eq!(row()[10], "11");
}

#[test]
fn 三轮次02_年初货币资金指向一月原表() {
    let mut c = book();
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price) VALUES
        ('B',202501,'202501',202501,0,'1199','银行存款','',1000000,0,1000000,0,1,7,'','',''),
        ('B',202502,'202502',202502,0,'1199','库存商品','',0,2000000,0,2000000,2,8,'','','')").unwrap();
    let a = json!({"from":202501,"to":202502,"readOnly":true,"kind":3});
    let r = crate::reports::run(&mut c, &a).unwrap();
    let row = &r["openingTrace"][0];
    assert_eq!(row["item"], "货币资金");
    assert_eq!(row["amount"], "100.00");
    assert_eq!((&row["src"], &row["line"]), (&json!("1"), &json!("7")));
    let s = crate::analysis::Suite::build(&mut c, &a).unwrap();
    assert!(s
        .graph
        .0
        .iter()
        .flat_map(|n| &n.sources)
        .any(|r| r["item"] == "货币资金" && r["src"] == "1" && r["line"] == "7"));
}

#[test]
fn 三轮03_累计表期初和期末同时偏移也要待核() {
    let c = book();
    for (k, n, o) in [
        ("B", 10, 100),
        ("B", 30, 150),
        ("J", 10, 0),
        ("J", 20, 0),
        ("J", 10, 0),
    ] {
        辅助行(&c, k, "", n, o);
    }
    c.execute_batch(
        "UPDATE entries SET p=CASE id WHEN 1 THEN 202601 WHEN 2 THEN 202602 ELSE 202598+id END;
        UPDATE entries SET rawp=p,cover=p; INSERT INTO flows SELECT * FROM monthly",
    )
    .unwrap();
    let t = q(
        &c,
        json!({"page":"明细","code":"1122","exactCode":true,"rawPeriod":"202603"}),
    );
    assert_eq!(t.opening, None);
    assert!(t.note.contains("账表") && t.ids == [(5, None)]);
}

#[test]
fn 三轮次01_旧缓存空字符串与明确零区分() {
    let c = 二轮累计();
    let path = std::path::PathBuf::from(c.path().unwrap());
    c.execute_batch(
        "UPDATE entries SET k='J',qty='' WHERE p=202601;
        INSERT INTO flows SELECT * FROM monthly WHERE p=202601;
        UPDATE flows SET qty=0 WHERE p=202601; DELETE FROM config WHERE key='保留分录缺失数量'",
    )
    .unwrap();
    drop(c);
    let c = db::open(&path).unwrap();
    assert_eq!(q(&c, json!({"page":"余额","code":"1002"})).rows[0][10], "");
}
