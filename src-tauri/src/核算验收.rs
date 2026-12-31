use crate::{analysis,db,monthly,reports,counterpart};
use anyhow::{Result,ensure};
use serde_json::{json,Value};
use std::{path::{Path,PathBuf},fs};

fn run(path:&Path, dest:&Path)->Result<()> {
    let mut c=db::open(path).map_err(anyhow::Error::msg)?;
    let name=path.file_stem().unwrap().to_string_lossy();
    let job=counterpart::jobs::Job::default();
    job.start(path.to_owned(),String::new(),None);
    let started=std::time::Instant::now();
    loop {
        let status=job.status();
        if status.starts_with("已完成"){break;}
        ensure!(!status.contains("停止") && started.elapsed().as_secs()<600,"{status}");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let scalar=|sql:&str|c.query_row(sql,[],|r|r.get::<_,i64>(0));
    let missing=scalar("WITH sides AS (SELECT i id,a n FROM allocation UNION ALL SELECT j,b FROM allocation),
        sums AS (SELECT id,sum(n) n FROM sides GROUP BY id)
        SELECT count(*) FROM entries LEFT JOIN sums USING(id) WHERE k='J'
        AND ifnull(n,0)<>ifnull(dr,0)-ifnull(cr,0)")?;
    let pending=scalar("SELECT count(distinct v) FROM allocation WHERE why LIKE '%待核%'")?;
    let ben=db::saved::benford(&c)?;
    let count=scalar("SELECT count(*) FROM entries WHERE k='J' AND abs(ifnull(dr,0))+abs(ifnull(cr,0))>0")?;
    let digits=ben["counts"].as_object().unwrap().values().flat_map(|x|x.as_object().unwrap().values()).flat_map(|x|x.as_array().unwrap()).map(|n|n.as_i64().unwrap()).sum::<i64>();
    let issues=db::audit::overview(&c)?;
    let periods=db::audit::sets(&c,"SELECT DISTINCT firstp,p,rawp FROM entries WHERE k='B' ORDER BY p")?;
    for period in periods {
        let from=period[0].parse::<i64>()?;
        let to=period[1].parse::<i64>()?;
        let year=to/100;
        let query=db::query::Query{page:"余额".into(),level:1,level_mode:"upto".into(),balance_mode:"原表".into(),from,to,raw_period:period[2].clone(),..Default::default()};
        let root=db::balance::view(&c,&query)?;
        let expanded=db::balance::view(&c,&db::query::Query{level:999,..query.clone()})?;
        let expanded_equal=root.meta["fullTotals"]==expanded.meta["fullTotals"];
        let aux=db::balance::view(&c,&db::query::Query{page:"辅助余额".into(),..query.clone()})?;
        let (n,jd,jc):(i64,i64,i64)=c.query_row("SELECT count(*),ifnull(sum(dr),0),ifnull(sum(cr),0) FROM entries WHERE k='J' AND p BETWEEN ? AND ?",[from,to],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
        let mut evidence=json!({"from":from,"to":to,"root":root.rows,"footer":root.meta["fullTotals"],"expanded":expanded.rows.len(),"same":expanded_equal,"aux":aux.rows.len(),"j":[n,jd,jc],"ben":[count,digits],"missing":missing,"pending":pending,"checks":issues});
        let mut errors=vec![];
        let mut profit=Value::Null;
        for flag in [false,true]{
            match reports::run(&mut c,&json!({"from":from,"to":to,"readOnly":true,"reclass":flag})){
                Ok(report)=>{
                    if !flag {profit=report["profit"].clone();}
                    else if profit!=report["profit"] {errors.push("重分类改变净利润".into());}
                    let key=if flag{"reclass"}else{"report"};
                    evidence[key]=json!({"balance":report["balance"],"income":report["income"],"checks":report["checks"],"profit":report["profit"],"pending":report["pending"],"warnings":report["warnings"],"missingBalance":report["missingBalance"],"missingIncome":report["missingIncome"],"coverage":report["coverage"]});
                }
                Err(e)=>errors.push(format!("报表 {flag}: {e:#}"))
            }
        }
        let args=json!({"mode":"多年度比较","first":year,"last":year,"kind":1,"batch":true});
        match analysis::Suite::build(&mut c,&args){
            Ok(s)=>{
                evidence["sheets"]=json!(s.sheets.len());
                evidence["valid"]=json!(s.valid());
                evidence["annual"]=s.options["annual"].clone();
                match analysis::excel::render(&s.graph,&s.sheets,&args, |_|Ok(())){
                    Ok(bytes)=>fs::write(dest.join(format!("{name}-{to}.xlsx")),bytes)?,
                    Err(e)=>errors.push(format!("分析导出 {e:#}"))
                }
            }
            Err(e)=>errors.push(format!("财务分析 {e:#}"))
        }
        let end:i64=c.query_row("SELECT max(?,ifnull(max(p),0)) FROM entries WHERE k='J' AND p/100=?",[to,year],|r|r.get(0))?;
        match monthly::read(&c,&json!({"from":year*100+1,"to":end,"mode":"continuous","runningBalance":true})){
            Ok(v)=>{evidence["months"]=v["periods"].clone();evidence["matrix"]=v["matrix"].clone();}
            Err(e)=>errors.push(format!("月度 {e:#}"))
        }
        let codes=root.rows.iter().map(|r|r[0].as_str()).collect::<Vec<_>>().join(",");
        if !codes.is_empty() {
            match monthly::run(&mut c,&json!({"from":to,"to":to,"code":codes,"trend":true,"mode":"continuous","runningBalance":false})) {
                Ok(v)=>{evidence["trend"]=v["trends"].clone();evidence["observed"]=v["rows"].clone();}
                Err(e)=>errors.push(format!("经营趋势 {e:#}"))
            }
        }
        evidence["errors"]=json!(errors);
        fs::write(dest.join(format!("{name}-{to}.json")),serde_json::to_vec(&evidence)?)?;
        println!("核验 {name} {to} {} 行 例外 {errors:?}",expanded.rows.len());
    }
    Ok(())
}

#[test]
#[ignore="在独立建账验收目录运行"]
fn 全模块逐户验收()->Result<()> {
    let source=PathBuf::from(std::env::var("CHECK_SOURCE")?);
    let dest=PathBuf::from(std::env::var("RESULTS")?);
    fs::create_dir(&dest)?;
    let mut books=Vec::new();
    for d in fs::read_dir(source)? {
        let p=d?.path();
        if p.extension().is_some_and(|s|s=="auditbook"){books.push(p);}
    }
    ensure!(!books.is_empty(),"无账套");
    books.sort_by_key(|p|std::cmp::Reverse(p.metadata().unwrap().len()));
    let mut failed=0;
    std::thread::scope(|s|{
        let mut tasks=Vec::new();
        for offset in 0..3{
            let dir=&dest;
            let files=&books;
            tasks.push(s.spawn(move ||{
                let mut n=0;
                for p in files.iter().skip(offset).step_by(3){
                    if let Err(e)=run(p,dir){println!("失败 {} {e:#}",p.display());n+=1;}
                }
                n
            }));
        }
        for t in tasks{failed+=t.join().unwrap();}
    });
    ensure!(failed==0,"失败 {failed} 户");
    Ok(())
}
