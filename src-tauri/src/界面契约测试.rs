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
    s.act(op, a, &AtomicU64::new(0)).unwrap()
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
    assert!(s.act("page", a, &AtomicU64::new(0)).is_err());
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
    assert_eq!(q(&c, json!({"exactAux":true,"aux":"客户:甲"})).len(), 1);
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
        == 5
    {
        c.execute_batch("alter table marks drop column tag;alter table marks drop column note;update schema_version set version=4").unwrap();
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
    assert!(s.act("patchMapping", a, &AtomicU64::new(0)).is_err());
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
        .act("previewMapping", a, &AtomicU64::new(0))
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
fn 收入成本按年展月与毛利率百分点() {
    let v = ask(
        &mut session(income()),
        "finance",
        json!({"from":202501,"to":202501,"kind":1}),
    );
    let y = &v["options"]["annual"][1];
    assert_eq!(y["months"].as_array().unwrap().len(), 12);
    assert_eq!(y["months"][0]["revenue"], 100.0);
    assert_eq!(y["marginPp"], 10.0);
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
    let a = d.export_job(&json!("A")).unwrap();
    let b = d.export_job(&json!("B")).unwrap();
    let n = a.load(std::sync::atomic::Ordering::SeqCst);
    d.cancel(Some(json!("B")));
    assert_eq!(a.load(std::sync::atomic::Ordering::SeqCst), n);
    assert_eq!(b.load(std::sync::atomic::Ordering::SeqCst), 1);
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
    assert!(s.act("page", a.clone(), &AtomicU64::new(0)).is_err());
    assert!(s
        .act(
            "explain",
            json!({"ticket":v["ticket"],"tabId":"乙","index":0}),
            &AtomicU64::new(0)
        )
        .is_err());
    assert!(ask(&mut s, "info", json!({}))["revision"].as_u64() > a["revision"].as_u64());
}
