use crate::{
    db::{
        balance,
        query::{money, Query},
    },
    importer::dims,
    reports::{signed, val, Catalog, Settings, Totals},
};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone, Serialize, Deserialize)]
pub struct Group {
    pub group: String,
    pub source: String,
    pub target: String,
    pub dir: i64,
    pub on: bool,
}
pub fn defaults() -> Vec<Group> {
    let mut rules = vec![];
    for (a, b) in [
        ("应收账款", "预收账款"),
        ("预付款项", "应付账款"),
        ("其他应收款", "其他应付款"),
    ] {
        for (x, y, dir) in [(a, b, -1), (b, a, 1)] {
            rules.push(Group {
                group: format!("{a} ↔ {b}"),
                source: format!("@{x}"),
                target: format!("@{y}"),
                dir,
                on: true,
            })
        }
    }
    rules
}
pub(crate) fn upgrade(c: &Connection) -> Result<()> {
    use crate::db::audit::sets;
    let rows = sets(
        c,
        "SELECT rowid,yr,version,point,code,object,data FROM adjustments",
    )?;
    let mut targets = BTreeMap::<(String, String, String, String, String), Vec<usize>>::new();
    let mut changes = vec![];
    for (i, r) in rows.iter().enumerate() {
        let mut options = BTreeSet::new();
        let mut sources = BTreeSet::new();
        let obj = |dims: &str, party: &str| {
            if r[5].contains(" / ") {
                format!(
                    "{party} / {}",
                    dims::decode(part(dims, &["合同"]).unwrap_or(""))
                )
            } else {
                party.to_owned()
            }
        };
        let mut stmt=c.prepare("SELECT o.dims,o.party,e.dims,e.party FROM original o JOIN entries e USING(id) WHERE o.code=?1 AND o.p/100=CAST(?2 AS INTEGER) AND o.k='H' AND (o.p<=CAST(?3 AS INTEGER) OR o.firstp=CAST(?3 AS INTEGER)+1)")?;
        let mut rs = stmt.query([&r[4], &r[1], &r[3]])?;
        while let Some(x) = rs.next()? {
            let v = |n| x.get::<_, Option<String>>(n).map(Option::unwrap_or_default);
            let old = obj(&v(0)?, &v(1)?);
            let new = obj(&v(2)?, &dims::decode(&v(3)?));
            if old == r[5] {
                options.insert(new.clone());
            }
            sources.insert((old, new));
        }
        if r[5].is_empty() && sources.is_empty() {
            options.insert(String::new());
        }
        let mut target = None;
        if options.len() == 1 {
            let to = options.pop_first().unwrap();
            let key = |s: String| (r[1].clone(), r[2].clone(), r[3].clone(), r[4].clone(), s);
            let many = sources.iter().any(|(a, b)| b == &to && a != &r[5]);
            let occupied = rows
                .iter()
                .any(|x| x[1..5] == r[1..5] && x[5] == to && x[0] != r[0]);
            targets.entry(key(to.clone())).or_default().push(i);
            if !many && !occupied {
                target = Some(to)
            }
        }
        changes.push(target);
    }
    for ids in targets.values().filter(|v| v.len() > 1) {
        for &i in ids {
            changes[i] = None;
        }
    }
    for (r, to) in rows.iter().zip(changes) {
        let mut data: Value = serde_json::from_str(&r[6])?;
        let valid =
            data.get("id").is_none() || data["id"] == json!([r[3].parse::<i64>()?, r[4], r[5]]);
        if let Some(to) = to.filter(|_| valid) {
            if to != r[5] {
                if data.get("id").is_some() {
                    data["id"][2] = json!(to);
                }
                c.execute(
                    "UPDATE adjustments SET object=?,data=? WHERE rowid=?",
                    params![to, data.to_string(), r[0]],
                )?;
            }
            let saved:String=c.query_row("SELECT data FROM adjustments WHERE yr=? AND version=? AND point=? AND code=? AND object=?",params![r[1],r[2],r[3],r[4],to],|x|x.get(0))?;
            ensure!(
                serde_json::from_str::<Value>(&saved)? == data,
                "重分类内容改变"
            );
        } else {
            c.execute("INSERT INTO pending(kind,summary,reason,original_key) VALUES('重分类',?,'升级后对象缺失、冲突或不唯一，已停用',?)",params![r[6],json!(r[1..6]).to_string()])?;
            c.execute("DELETE FROM adjustments WHERE rowid=?", [&r[0]])?;
        }
    }
    Ok(())
}

pub fn save(c: &Connection, y: i64, v: &str, e: &Value) -> Result<Value> {
    let id = &e["id"];
    let p = id[0].as_i64().context("缺少时点")?;
    ensure!(
        p / 100 == y && id[1].is_string() && id[2].is_string(),
        "无效的来源"
    );
    c.execute(
        "INSERT OR REPLACE INTO adjustments VALUES(?,?,?,?,?,?)",
        params![y, v, p, id[1].as_str(), id[2].as_str(), e.to_string()],
    )?;
    Ok(id.clone())
}
fn target<'a>(name: &str, cat: &'a Catalog, local: &'a Catalog, dir: i64) -> Result<&'a str> {
    let r = if let Some(item) = name.strip_prefix('@') {
        cat.get(item)
    } else {
        local.get(name)
    }
    .context("找不到唯一转入科目或直接承接项目")?;
    ensure!(
        matches!(r.kind.as_str(), "资产" | "负债")
            && r.side * r.show == dir
            && cat[&r.item].side == dir,
        "转入项目或方向不适用"
    );
    Ok(&r.item)
}
fn part<'a>(s: &'a str, keywords: &[&str]) -> Option<&'a str> {
    dims::parts(s)
        .filter_map(|x| x.split_once(':'))
        .find(|(k, _)| keywords.iter().any(|w| k.contains(w)))
        .map(|(_, v)| v)
}
pub fn apply(
    c: &Connection,
    p: i64,
    q: &Query,
    cfg: &Settings,
    cat: &Catalog,
    local: &Catalog,
    raw: &Totals,
    t: &mut Totals,
    v: &str,
    warnings: &mut BTreeSet<String>,
    unavailable: &mut BTreeSet<String>,
) -> Result<Vec<Value>> {
    let aux = balance::for_reclass(c, q)?;
    let (aliases, _) = crate::analysis::active_aliases(c)?;
    let mut out = vec![];
    let mut used = BTreeSet::new();
    let mut granularities = BTreeMap::new();
    let catalog = balance::catalog(c, "")?;
    for g in cfg.groups.iter().filter(|g| g.on) {
        ensure!(matches!(g.dir, -1 | 1), "请选择余额方向");
        let dest = target(&g.target, cat, local, g.dir)?;
        for (code, r) in local {
            if g.source != *code && g.source != format!("@{}", r.item) {
                continue;
            }
            ensure!(
                matches!(r.kind.as_str(), "资产" | "负债")
                    && r.item != dest
                    && r.side * r.show == cat[&r.item].side,
                "来源和目标须为不同且方向确定的直接项目"
            );
            let contract = matches!(dest, "合同资产" | "合同负债")
                || matches!(r.item.as_str(), "合同资产" | "合同负债");
            if !raw.contains_key(code) && !unavailable.contains(&r.item) {
                continue;
            }
            let mut block = |to: &str| {
                unavailable.insert(r.item.clone());
                unavailable.insert(to.to_owned());
                if to == "合同负债" {
                    unavailable.insert("其他流动负债".into());
                }
            };
            if !raw.contains_key(code) {
                block(dest);
                continue;
            }
            let mut main = crate::db::setting(c, &format!("rule:{code}"))?;
            if main.is_empty() {
                if let Some(auto) = catalog
                    .get(code)
                    .and_then(|v| v["auto"].as_str())
                    .filter(|k| crate::importer::parse::party_kind(k))
                {
                    main = auto.to_owned();
                }
            }
            let mut blanks = BTreeMap::new();
            if let Some(prev) = granularities.insert((code, g.dir), contract) {
                ensure!(
                    prev == contract,
                    "{p} {code} 合同与普通规则重复使用同一来源"
                )
            }
            let mut objects =
                BTreeMap::<String, (i128, Option<i128>, bool, BTreeSet<String>)>::new();
            let mut legacy = BTreeMap::<String, BTreeSet<String>>::new();
            let mut has_party = false;
            let mut has_aux = false;
            let mut sum = 0i128;
            let mut unknown = false;
            let mut missing_objects = BTreeSet::new();
            for a in aux.rows.iter().filter(|a| a[0] == *code) {
                if a[13].contains(balance::SOURCE) {
                    warnings.insert(balance::NOTICE.into());
                }
                let dims = &a[3];
                has_aux = true;
                let (_, party) = crate::importer::parse::primary(
                    code,
                    &a[1],
                    dims,
                    &main,
                    dims::parts(dims).count(),
                );
                let party = dims::encode(&party);
                let party = if !main.is_empty() && !matches!(main.as_str(), "部门" | "项目") {
                    part(dims, &[&main]).unwrap_or(&party)
                } else {
                    party.as_ref()
                };
                if party.is_empty()
                    && part(
                        dims,
                        &[
                            "客户",
                            "供应商",
                            "个人",
                            "往来",
                            "客商",
                            "员工",
                            "职员",
                            "人员档案",
                            "职工档案",
                        ],
                    )
                    .is_some()
                {
                    unknown = true;
                    has_party = true
                }
                has_party |= !party.is_empty();
                let id = part(dims, &["合同"]).unwrap_or("");
                let qualified = dims::parts(dims)
                    .find(|part| {
                        part.split_once(':').is_some_and(|(k, v)| {
                            v == party
                                && (k == main
                                    || main.is_empty() && crate::importer::parse::party_kind(k))
                        })
                    })
                    .or_else(|| {
                        dims::parts(dims).find(|part| {
                            part.split_once(':').is_some_and(|(k, v)| {
                                v == party && crate::importer::parse::party_kind(k)
                            })
                        })
                    })
                    .unwrap_or(party);
                let blank = dims.is_empty()
                    || !dims.contains('；')
                        && dims
                            .split_once(':')
                            .is_some_and(|(_, v)| v == "未列明辅助项目");
                let obj = if blank {
                    let src = a[14].parse::<i64>().unwrap_or_default();
                    let line = a[15].parse::<i64>().unwrap_or_default();
                    let key = json!(["空辅助", src, line]).to_string();
                    blanks.insert(key.clone(), [src, line]);
                    key
                } else if contract {
                    format!("{} / {}", dims::decode(party), dims::decode(id))
                } else if let Some((identity, _)) =
                    aliases.get(&format!("{}:{}", p / 100, dims::decode(qualified)))
                {
                    format!("合并:{identity}")
                } else {
                    dims::decode(qualified).into_owned()
                };
                if !contract && !party.is_empty() {
                    legacy
                        .entry(dims::decode(party).into_owned())
                        .or_default()
                        .insert(obj.clone());
                }
                let open = p == q.from - 1;
                let b = signed(a, if open { 4 } else { 8 })?;
                let Some(n) = b else {
                    missing_objects.insert(obj);
                    unknown = true;
                    continue;
                };
                let row = objects.entry(obj).or_default();
                row.0 += i128::from(n);
                sum += i128::from(n);
                row.2 |= blank || contract && (id.is_empty() || party.is_empty());
                if let Some(tax) = part(dims, &["增值税", "税额"]) {
                    row.1 = Some(row.1.unwrap_or(0) + i128::from(val(tax)?))
                }
                if let Some(keys) = aux.aux_members.get(&(code.clone(), dims.clone())) {
                    row.3.extend(keys.iter().map(|(_, key)| key.clone()));
                }
            }
            let mut missing_aux = false;
            if !contract && !has_party && blanks.is_empty() || objects.is_empty() {
                missing_aux = !has_aux && c.prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM entries WHERE k='B' AND code=? AND p BETWEEN ? AND ? AND enabled IN ('是','启用','1'))"
                )?.query_row(params![code, p / 100 * 100 + 1, if q.to%100==12 {q.to+87} else {q.to}], |row| row.get::<_,bool>(0))?;
                // 有些账套直接以往来末级区分客户，多户合计为零不能证明各户余额。
                if !has_aux {
                    if let Some(root) = balance::ancestors(code).next() {
                        missing_aux |= c.prepare_cached("SELECT EXISTS(
                            SELECT 1 FROM issues i JOIN issues j ON j.item=i.item AND j.p=i.p AND j.code<>i.code
                            AND json_extract(j.evidence,'$.from')=json_extract(i.evidence,'$.from')
                            WHERE i.item='红冲归零' AND i.code=?1 AND is_child_code(?2,j.code)
                            AND i.p BETWEEN ?3 AND ?3/100*100+12 AND json_extract(i.evidence,'$.from')<=?3
                        )")?.query_row(params![code,root,q.to],|r|r.get::<_,bool>(0))?;
                    }
                }
                objects.clear();
                objects.insert(
                    String::new(),
                    (
                        i128::from(raw[code]),
                        None,
                        contract || missing_aux || has_aux && (!has_party || unknown),
                        BTreeSet::new(),
                    ),
                );
            } else if sum != i128::from(raw[code]) {
                objects.entry(String::new()).or_default().0 += i128::from(raw[code]) - sum;
                unknown = true
            }
            // 未列户仍缺余额依据，不能推零。原表四项已核平且独立列示的其他对象可单独处理。
            let separate = unknown
                && !missing_objects.is_empty()
                && !missing_objects.contains("")
                && !contract
                && sum == i128::from(raw[code])
                && c.prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM issues WHERE item='辅助余额核对'
                    AND code=?1 AND p=?2 AND status='已相符' AND json_extract(evidence,'$.from')=?3
                    AND json_array_length(json_extract(evidence,'$.checked'))=4)
                    AND EXISTS(SELECT 1 FROM issues WHERE item='账表发生核对'
                    AND code=?1 AND p=?2 AND status='已相符' AND json_extract(evidence,'$.from')=?3)
                    AND NOT EXISTS(SELECT 1 FROM issues WHERE item='辅助余额核对' AND code=?1
                    AND p>=?2 AND json_extract(evidence,'$.from')<=?3 AND status<>'已相符')",
                )?
                .query_row(params![code, q.to, q.from], |r| r.get::<_, bool>(0))?;
            if separate
                || (missing_aux || unknown)
                    && !objects
                        .values()
                        .any(|(n, _, _, _)| n.signum() == i128::from(g.dir))
            {
                block(dest);
            }
            if missing_aux || unknown {
                warnings.insert(format!("{p} {code} 重分类待核，分户余额缺失或与总账不符"));
            }
            let mut old_keys = BTreeMap::<String, Vec<String>>::new();
            let mut ambiguous = BTreeSet::new();
            for (text, keys) in legacy {
                if keys.len()==1 {
                    old_keys.entry(keys.into_iter().next().unwrap()).or_default().push(text);
                }else if c.query_row("SELECT EXISTS(SELECT 1 FROM adjustments WHERE yr=? AND version=? AND point=? AND code=? AND object=?)",params![p/100,v,p,code,text],|r|r.get::<_,bool>(0))?{
                    warnings.insert(format!("{p} {code} 旧重分类对象 {text} 对应多个辅助类别，已停用，请复核"));
                    ambiguous.extend(keys);
                }
            }
            for (obj, (n, tax, uncertain, keys)) in objects {
                let aux_filter = keys.first().cloned().unwrap_or_default();
                let n = i64::try_from(n).context("重分类分户余额超限")?;
                let tax = tax
                    .map(i64::try_from)
                    .transpose()
                    .context("重分类税额超限")?;
                if n.signum() != g.dir {
                    continue;
                }
                ensure!(
                    used.insert((code.clone(), obj.clone())),
                    "{p} {code} {obj} 跨组重复转出"
                );
                let key = json!([p, code, obj]);
                let load = |k: &str| {
                    c.query_row("SELECT data FROM adjustments WHERE yr=? AND version=? AND point=? AND code=? AND object=?",params![p/100,v,p,code,k],|r|r.get::<_,String>(0)).optional()
                };
                let mut data = load(&obj)?;
                let mut legacy_id = Value::Null;
                if data.is_none() {
                    if let Some(keys) = old_keys.get(&obj) {
                        for k in keys {
                            if let Some(old) = load(k)? {
                                if keys.len() == 1 && !obj.starts_with("合并:") {
                                    data = Some(old);
                                    legacy_id = json!([p, code, k]);
                                } else {
                                    warnings.insert(format!(
                                        "{p} {code} 旧重分类对象已归并，已停用，请复核"
                                    ));
                                    ambiguous.insert(obj.clone());
                                }
                            }
                        }
                    }
                }
                let available = n.checked_abs().context("重分类可转金额超限")?;
                let edit: Value = serde_json::from_str(data.as_deref().unwrap_or("null"))?;
                let chosen = edit["target"]
                    .as_str()
                    .filter(|x| !x.is_empty())
                    .unwrap_or(&g.target);
                let to = target(chosen, cat, local, g.dir)?;
                ensure!(r.item != to, "不能转回原项目");
                let vat = if to == "合同负债" {
                    edit["tax"]
                        .as_str()
                        .filter(|x| !x.is_empty())
                        .map(val)
                        .transpose()?
                        .or(tax)
                } else {
                    Some(0)
                };
                let tax = vat.unwrap_or(0);
                ensure!(tax >= 0 && tax <= available, "税额超出可转余额");
                let explicit = edit["amount"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(val)
                    .transpose()?;
                let pending = (uncertain
                    || ambiguous.contains(&obj)
                    || unknown && (!separate || missing_objects.contains(&obj))
                    || has_party && obj.is_empty()
                    || vat.is_none()
                    || to == "合同负债" && !contract)
                    && explicit.is_none();
                let amt = explicit.unwrap_or(available - tax);
                ensure!(
                    amt >= 0 && amt <= available - tax,
                    "{code} {obj} 累计转出超过原可转余额"
                );
                let included = !pending && edit["include"].as_bool().unwrap_or(true);
                let blank = blanks.get(&obj);
                let unassigned = blank.map(|_| {
                    if crate::importer::parse::party_kind(&main) {
                        main.as_str()
                    } else {
                        "原始组合"
                    }
                });
                let source = if let Some(row) = blank {
                    Some(*row)
                } else {
                    c.query_row("SELECT src,line FROM entries WHERE k IN ('H','B') AND code=?1 AND p/100=?2 AND (min(p,p/100*100+12)<=?3 OR firstp=?3+1) AND (k='B' OR instr(dims,?4)>0) ORDER BY k='H' DESC,p DESC,id LIMIT 1",params![code,p/100,p,aux_filter],|r|Ok([r.get::<_,i64>(0)?,r.get::<_,i64>(1)?])).optional()?
                };
                if pending {
                    block(to);
                    warnings.insert(format!(
                        "{p} {code} 重分类待核，未纳入本项调整，请查看重分类明细"
                    ));
                }
                if included {
                    let from = i64::try_from(
                        -(i128::from(amt) + i128::from(tax))
                            * i128::from(g.dir)
                            * i128::from(cat[&r.item].side),
                    )
                    .context("重分类转出金额超限")?;
                    crate::reports::put(t, &r.item, from)?;
                    crate::reports::put(t, to, amt)?;
                    if tax != 0 {
                        crate::reports::put(t, "其他流动负债", tax)?;
                    }
                }
                out.push(json!({"id":key,"legacyId":legacy_id,"point":p,"group":g.group,"code":code,"source":r.item,"object":if blank.is_some(){""}else{&obj},"unassigned":unassigned,"aux":if blank.is_some(){String::new()}else{dims::decode(&aux_filter).into_owned()},"auxKey":if blank.is_some(){""}else{&aux_filter},"auxKeys":if blank.is_some(){json!([])}else{json!(keys)},"exactAux":blank.is_none()&&!keys.is_empty(),"dimFilters":[],"target":chosen,"item":to,"dir":g.dir,"available":money(available),"tax":vat.map(money),"amount":money(amt),"include":included,"pending":pending,"manual":data.is_some(),"origin":source}));
            }
        }
    }
    Ok(out)
}
