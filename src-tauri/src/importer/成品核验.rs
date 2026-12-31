use super::Sheet;
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write;

fn hash(value: Value) -> String {
    let bytes = Sha256::digest(value.to_string().as_bytes());
    let mut text = String::with_capacity(64);
    for byte in bytes.iter() { write!(text, "{byte:02x}").unwrap(); }
    text
}

fn normalized(cells: &[String], integers: &[usize], money: std::ops::Range<usize>, places: usize) -> Result<Vec<Value>> {
    let mut result=Vec::with_capacity(cells.len());
    for (i,s) in cells.iter().enumerate() {
        result.push(if s.is_empty(){Value::Null}
        else if integers.contains(&i) {json!(s.parse::<u64>()?)}
        else if money.contains(&i) {
            let (whole,fract)=s.split_once('.').unwrap_or((s,""));
            ensure!(fract.len()<=places,"原表金额超出声明精度 {s}");
            let units=format!("{whole}{fract:0<places$}").parse::<i128>()?;
            json!(units.to_string())
        } else {json!(s)});
    }
    Ok(result)
}

pub(super) fn verify(book:&[Sheet], note:&Sheet, places:usize)->Result<Vec<Vec<String>>> {
    let data=&book[0];
    let get=|name:&str|book.iter().find(|s|s.sheet==name).with_context(||format!("缺少{name}，请重新清洗"));
    let rows=&get("账表行标识")?.rows;
    let scope=&get("行口径")?.rows;
    ensure!(rows.len()==data.rows.len() && rows.len()==scope.len() &&
        rows[0].join(" ")=="版本 归属校验 主表行号 科目编码 行类型 直接上级编码 展示级次 行校验" &&
        scope[0].join(" ")=="主表行号 维度组 覆盖范围 控制来源 级次依据 父状态 原始六列 未分配差额",
        "余额表及标识的表头、行数须一致");
    let mut meta=vec![];
    for row in &note.rows{
        let ints:&[usize]=match row[0].as_str(){
            "元信息" if matches!(row[1].as_str(),"协议版本"|"金额精度")=>&[2],
            "列角色"=>&[3], _=>&[]
        };
        meta.push(normalized(row,ints,0..0,places)?);
    }
    let raw=if data.trace.is_empty(){Value::Null}else{
        let mut t=vec![json!(data.trace[0])];
        for row in data.trace.iter().skip(1){t.push(json!(normalized(row,&[11],5..9,places)?));}
        json!(t)
    };
    let mut ranges=vec![json!(scope[0])];
    for row in scope.iter().skip(1){ranges.push(json!(normalized(row,&[0],0..0,places)?));}
    let owner=hash(json!([meta,data.rows[0],raw,ranges]));
    let mut tree=BTreeMap::new();
    let mut result=vec![vec![]];
    for (i,id) in rows.iter().enumerate().skip(1) {
        let n=i+1;
        let r=&data.rows[i];
        let a=&scope[i];
        ensure!(id.len()==8 && a.len()==8 && r.len()>=11 && id[0]=="1" && id[1]==owner &&
            id[2]==n.to_string() && a[0]==id[2] && !id[3].is_empty() && r[0]==id[3],
            "余额表第{n}行归属错误，请重新清洗");
        let mut signed=normalized(&id[..7],&[0,2,6],0..0,places)?;
        let cells=normalized(r,&[10],4..10,places)?;
        if !a[6].is_empty() {
            let [od,oc,d,c,ed,ec]:[i64;6]=serde_json::from_str(&a[6])?;
            let val=|j:usize| cells[j].as_str().unwrap_or("0").parse::<i64>();
            ensure!(od.checked_sub(oc)==val(4)?.checked_sub(val(5)?) &&
                d==val(6)? && c==val(7)? && ed.checked_sub(ec)==val(8)?.checked_sub(val(9)?),
                "余额表第{n}行原始借贷金额与主表不符");
        }
        signed.push(json!(cells));
        ensure!(hash(json!(signed))==id[7],"余额表第{n}行内容已变更");
        let control=id[4]=="科目汇总";
        ensure!(control!=r[10].is_empty() && control==a[1].is_empty(),"第{n}行属性矛盾");
        if control{
            ensure!(tree.insert(id[3].as_str(),(&id[5],id[6].parse::<usize>()?,&a[5])).is_none(),"同科目重复汇总");
        }else{
            ensure!(matches!(id[4].as_str(),"辅助明细"|"未列明辅助明细") && matches!(a[2].as_str(),"完整"|"部分"|"未知"),"第{n}行明细范围错误");
        }
        result.push([&id[4..7],&a[1..]].concat());
    }
    for (id,line) in rows.iter().zip(&result).skip(1) {
        let &(p,d,state)=tree.get(id[3].as_str()).context("缺少控制行")?;
        let valid=match state.as_str(){
            "根"=>p.is_empty() && d==1,
            "未知"=>p.is_empty() && d==0,
            "有上级"=>tree.get(p.as_str()).is_some_and(|item|item.1.checked_add(1)==Some(d)),
            _=>false
        };
        ensure!(valid && p==&line[1] && d.to_string()==line[2] && state==&line[7],"科目 {} 父级校验失败",id[3]);
    }
    Ok(result)
}