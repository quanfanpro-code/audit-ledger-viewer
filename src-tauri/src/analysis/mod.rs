#[cfg(test)]
mod tests;

use crate::{
    db::{self, audit::sets, query::money},
    reports,
};
use anyhow::{ensure, Context, Result};
use rusqlite::Connection;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap as Map, BTreeSet as Set, VecDeque};
use std::sync::Arc;
mod graph;
mod period;
mod rules;
use graph::*;
use period::*;
fn strv(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}
fn arr(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

pub mod excel;
mod parties;
mod sheets;
const TITLES: [&str; 10] = [
    "报表结构分析",
    "收入成本分析",
    "期间费用分析",
    "盈利能力分析",
    "偿债能力分析",
    "营运能力分析",
    "成长能力分析",
    "往来及集中度分析",
    "趋势及异常波动分析",
    "杜邦分析",
];
const FEES: [&str; 4] = ["销售费用", "管理费用", "研发费用", "财务费用"];
#[derive(Default)]
pub struct Frame {
    pub ids: Map<String, Id>,
    version: String,
    order: Vec<String>,
    meaning: Map<String, Value>,
    pub bases: Map<String, String>,
    points: Set<String>,
    pub info: Set<String>,
    pub warnings: Set<String>,
    pub details: Set<String>,
    pub business: Set<String>,
    detail_codes: Map<String, Set<String>>,
    incomplete_dims: Set<String>,
    pub plain: bool,
    pub dupont_mismatch: bool,
    pub parties: Map<String, [Id; 4]>,
    pub labels: Map<String, String>,
}
impl Frame {
    fn id(&self, k: &str) -> Id {
        self.ids.get(k).copied().unwrap_or(0)
    }
    fn formula(&mut self, g: &mut Graph, name: &str, op: &str, keys: &[&str]) {
        let deps = keys.iter().map(|k| self.id(k)).collect::<Vec<_>>();
        let id = g.op(name, op, &deps);
        self.ids.insert(name.into(), id);
    }
    fn dupont(&self, g: &Graph) -> Value {
        let node = |k: &str| {
            let id = self.id(k);
            let n = &g.0[id];
            let mut v = json!({"name":k,"id":id,"value":n.value,"state":n.state,"reason":n.reason});
            if let Some(key) = match k {
                "平均总资产" => Some("资产合计"),
                "平均所有者权益" => Some("权益合计"),
                _ => None,
            } {
                v["opening"] = json!(g.0[self.id(&format!("期初{key}"))].value);
                v["closing"] = json!(g.0[self.id(key)].value);
                v["average"] = v["value"].clone();
            }
            v
        };
        let mut root = node("净资产收益率");
        root["children"] = Value::Array(
            [
                ("销售净利率", "净利润", "营业收入"),
                ("总资产周转率", "营业收入", "平均总资产"),
                ("权益乘数", "平均总资产", "平均所有者权益"),
            ]
            .into_iter()
            .map(|(k, x, y)| {
                let mut v = node(k);
                v["children"] = json!([node(x), node(y)]);
                v
            })
            .collect(),
        );
        root
    }
    fn derive(&mut self, g: &mut Graph, p: &Period) {
        let factor = if p.factor == 1. {
            g.input("不年化", "1")
        } else {
            let year = g.input("全年月数", "12");
            let count = g.input("实际月数", &(serial(p.to) - serial(p.from) + 1).to_string());
            g.op("年化系数", "ratio", &[year, count])
        };
        self.ids.insert("年化系数".into(), factor);
        for k in ["资产合计", "权益合计", "应收账款", "存货", "应付账款"] {
            let name = match k {
                "资产合计" => "平均总资产".to_owned(),
                "权益合计" => "平均所有者权益".to_owned(),
                _ => format!("平均{k}"),
            };
            self.formula(g, &name, "avg", &[&format!("期初{k}"), k]);
        }
        for (name, op, keys) in [
            ("毛利", "sub", &["营业收入", "营业成本"][..]),
            ("毛利率", "ratio", &["毛利", "营业收入"]),
            ("销售净利率", "ratio", &["净利润", "营业收入"]),
            ("权益乘数", "ratio", &["平均总资产", "平均所有者权益"]),
            (
                "净资产收益率",
                "turn",
                &["净利润", "平均所有者权益", "年化系数"],
            ),
            (
                "总资产净利率",
                "turn",
                &["净利润", "平均总资产", "年化系数"],
            ),
            ("息税前利润", "sum", &["利润总额", "利息支出"]),
            (
                "总资产报酬率",
                "turn",
                &["息税前利润", "平均总资产", "年化系数"],
            ),
            ("资产负债率", "ratio", &["负债合计", "资产合计"]),
            ("速动资产", "sub", &["流动资产合计", "存货"]),
            ("流动比率", "ratio", &["流动资产合计", "流动负债合计"]),
            ("速动比率", "ratio", &["速动资产", "流动负债合计"]),
            ("利息保障倍数", "ratio", &["息税前利润", "利息支出"]),
        ] {
            self.formula(g, name, op, keys)
        }
        for k in ["流动比率", "速动比率"] {
            g.0[self.id(k)].percent = false
        }
        // 周转次数按选项年化，天数始终和其分子的期间一致。
        if p.ok {
            let months = if p.factor == 1. {
                serial(p.to) - serial(p.from) + 1
            } else {
                12
            };
            let days = g.input("期间月数×365", &(365 * months).to_string());
            let year = g.input("全年月数", "12");
            self.ids.insert(
                "周转折算天数".into(),
                g.op("周转折算天数", "ratio", &[days, year]),
            );
        }
        for k in ["应收账款", "存货", "应付账款", "总资产"] {
            let turn = format!("{k}周转率");
            self.formula(
                g,
                &turn,
                "turn",
                &[
                    if matches!(k, "存货" | "应付账款") {
                        "营业成本"
                    } else {
                        "营业收入"
                    },
                    &format!("平均{k}"),
                    "年化系数",
                ],
            );
            self.formula(
                g,
                &format!("{k}周转天数"),
                "ratio",
                &["周转折算天数", &turn],
            )
        }
        self.formula(
            g,
            "杜邦乘积",
            "mul",
            &["销售净利率", "总资产周转率", "权益乘数"],
        );
        let id = self.id("杜邦乘积");
        g.0[id].percent = true;
        if let Some((a, b)) = g.0[id].value.zip(g.0[self.id("净资产收益率")].value) {
            self.dupont_mismatch = (a - b).abs() >= 1e-10 * a.abs().max(1.);
            if self.dupont_mismatch {
                self.info.insert("杜邦勾稽差异，请复核".into());
            }
        } else {
            self.info
                .insert("杜邦因子缺数或分母为零，跳过乘积核对".into());
        }
        for key in self.business.clone() {
            if self
                .incomplete_dims
                .iter()
                .any(|prefix| key.starts_with(prefix))
            {
                continue;
            }
            self.formula(
                g,
                &format!("{key}·毛利"),
                "sub",
                &[&format!("{key}·收入"), &format!("{key}·成本")],
            );
            self.formula(
                g,
                &format!("{key}·毛利率"),
                "ratio",
                &[&format!("{key}·毛利"), &format!("{key}·收入")],
            );
        }
    }
}
fn normalize(s: &str) -> String {
    s.replace([' ', '　', '\t'], "")
        .replace(['—', '_', '\\', '-'], "/")
        .replace('（', "(")
        .replace('）', ")")
}
fn group_accounts(a: &Value) -> Result<Map<String, String>> {
    let mut map = Map::new();
    for r in arr(&a["align"]) {
        let y = r["year"].as_i64().context("请填对照年份")?;
        ensure!((1900..=9999).contains(&y), "对照年份应为四位数字");
        let key = format!("{y}:{}", strv(&r["code"]).trim());
        let name = strv(&r["name"]).trim();
        ensure!(
            !name.is_empty()
                && !strv(&r["code"]).is_empty()
                && map.insert(key.clone(), name.into()).is_none(),
            "{key} 来源重复分配或缺少对照名称"
        );
    }
    Ok(map)
}
#[derive(Default)]
struct BusinessLabels {
    keys: Map<(String, Vec<(String, String)>), String>,
    used: Set<String>,
}
impl BusinessLabels {
    fn label(&mut self, name: String, filters: &[(String, String)]) -> String {
        let dim = name.split_once('：').unwrap().0;
        self.keys
            .entry((dim.into(), filters.to_vec()))
            .or_insert_with(|| {
                let mut label = name.clone();
                let mut i = 1;
                while !self.used.insert(label.clone()) {
                    i += 1;
                    label = format!("{name}（组合{i}）");
                }
                label
            })
            .clone()
    }
}
// 同码跨月改用途时，利润表追溯行保留了当月的期间和列报方向。
fn trace_scope(r: &Value, entry: &Value, from: i64, to: i64) -> (i64, i64, i64) {
    let period = strv(&entry[11]).parse::<i64>().ok();
    let sign = strv(&entry[12]).parse::<i64>().unwrap_or_else(|_| {
        let rule = &r["accounts"][strv(&entry[1])];
        rule["side"].as_i64().unwrap() * rule["show"].as_i64().unwrap()
    });
    (period.unwrap_or(from), period.unwrap_or(to), sign)
}

pub(crate) type Cache<K, T> = VecDeque<(K, Arc<T>)>;
pub(crate) type ReportCache = Cache<(i64, i64, Option<bool>), Value>;

pub(crate) fn cached<K: PartialEq, T>(
    cache: &mut Cache<K, T>,
    key: K,
    build: impl FnOnce() -> Result<T>,
) -> Result<Arc<T>> {
    let value = if let Some(i) = cache.iter().position(|(k, _)| *k == key) {
        cache.remove(i).unwrap().1
    } else {
        Arc::new(build()?)
    };
    cache.push_front((key, value.clone()));
    cache.truncate(16);
    Ok(value)
}

fn frame(
    labels: &mut BusinessLabels,
    c: &mut Connection,
    g: &mut Graph,
    p: &mut Period,
    a: &Value,
    align: &Map<String, String>,
    parties: &parties::Aliases,
    report: &mut impl FnMut(&mut Connection, i64, i64) -> Result<Arc<Value>>,
) -> Result<Frame> {
    let mut f = Frame::default();
    let mut flows = Map::<String, Vec<Id>>::new();
    let mut last = Arc::new(Value::Null);
    let mut source = Map::<String, Vec<Value>>::new();
    let mut businesses = Map::new();
    let mut accounts = Map::new();
    let cross = p.from / 100 != p.to / 100;
    let mut same_forms = true;
    let mut missing_revenue = false;
    let mut meanings = Map::new();
    let mut presentation = Vec::new();
    let mut changed = Set::new();
    let mut allocations = Map::<(String, String), i128>::new();
    for y in p.from / 100..=p.to / 100 {
        let from = p.from.max(y * 100 + 1);
        let to = p.to.min(y * 100 + 12);
        let r = report(c, from, to)?;
        let v = strv(&r["version"]);
        f.version = v.into();
        let mut order = arr(&r["balance"])
            .iter()
            .chain(arr(&r["income"]))
            .map(|x| strv(&x[0]).to_owned())
            .collect::<Vec<_>>();
        for k in &order {
            f.meaning.insert(
                k.clone(),
                json!([r["catalog"][k], r["settings"]["forms"][k]]),
            );
        }
        reports::merge_order(&mut order, &f.order);
        f.order = order;
        f.plain = matches!(reports::VERSIONS[v][2].as_str(), Some("企业" | "小企业"));
        f.info.insert(format!(
            "{} · {}",
            v,
            if r["settings"]["enabled"] == true {
                "已重分类"
            } else {
                "原账"
            }
        ));
        for warning in arr(&r["warnings"]) {
            f.warnings.insert(strv(warning).into());
        }
        if !last.is_null() && last["settings"]["forms"] != r["settings"]["forms"] {
            same_forms = false;
        }
        // 期末余额不能沿用上个年度已消失的科目。
        accounts.clear();
        let mut local = Map::<String, Vec<Id>>::new();
        for x in arr(&r["trace"]) {
            let item = strv(&x[0]);
            let code = strv(&x[1]);
            let name = strv(&x[2]);
            let kind = strv(&r["accounts"][code]["kind"]);
            let period = strv(&x[11]).parse::<i64>().ok();
            let src = json!({"item":item,"code":code,"name":name,"amount":x[3],"from":period.unwrap_or(from),"to":period.unwrap_or(to),"why":x[8],"src":x[9],"line":x[10]});
            if strv(&x[8]).contains("推算") {
                f.info
                    .insert("由序时账推算，须复核基准和中间分录完整性".into());
            }
            source.entry(item.into()).or_default().push(src.clone());
            source
                .entry(format!("{kind}合计"))
                .or_default()
                .push(src.clone());
            let key = format!("科目:{code}");
            if cross {
                let meaning = (&r["accounts"][code], normalize(name));
                if meanings
                    .insert(key.clone(), (meaning.0.clone(), meaning.1.clone()))
                    .is_some_and(|old| old.0 != *meaning.0 || old.1 != meaning.1)
                {
                    changed.insert(key.clone());
                }
            }
            let id = g.input(&key, strv(&x[3]));
            g.0[id].sources.push(src);
            if matches!(kind, "费用" | "收入") {
                flows.entry(key).or_default().push(id);
            } else {
                accounts.insert(key, id);
            }
            if FEES.contains(&item) || matches!(item, "营业收入" | "营业成本") {
                let norm = normalize(name);
                let suffix = if FEES.contains(&item) {
                    norm.split_once('/').map(|(_, n)| n).unwrap_or(&norm)
                } else {
                    &norm
                };
                let n = align
                    .get(&format!("{y}:{code}"))
                    .map(String::as_str)
                    .unwrap_or(suffix);
                let label = if FEES.contains(&item) {
                    let k = format!("{item} · {n}");
                    f.details.insert(k.clone());
                    k
                } else {
                    let n = n.replace("收入", "").replace("成本", "");
                    let n = if n.is_empty() {
                        "未细分".to_owned()
                    } else {
                        n
                    };
                    let n = format!("科目：{n}");
                    f.business.insert(n.clone());
                    format!(
                        "{n}·{}",
                        if item == "营业收入" {
                            "收入"
                        } else {
                            "成本"
                        }
                    )
                };
                f.detail_codes
                    .entry(label.clone())
                    .or_default()
                    .insert(code.into());
                businesses.insert(label.clone(), item.to_string());
                local.entry(label).or_default().push(id)
            }
        }
        if f.plain && (a["kind"] == 1 || a["batch"] == true) {
            // 只用已映射的主账及核对相符的辅助行。两个维度各自展示，均不再进入营业收入或成本合计。
            let flows = db::balance::aux_flows(c)?;
            let business = db::balance::BUSINESS_ONLY;
            for entry in arr(&r["trace"]) {
                let code = strv(&entry[1]);
                let item = strv(&entry[0]);
                if !matches!(item, "营业收入" | "营业成本")
                    || arr(&r["missingIncome"]).iter().any(|k| k == item)
                {
                    continue;
                }
                let (from, to, sign) = trace_scope(&r, entry, from, to);
                let effective = db::audit::effective("entries");
                let linked = db::audit::verified_link("entries");
                let covered = db::balance::aux_covered();
                // 用辅助明细的有效分录和完整键同时归集、联查。未核平的拆分不能混进同键的正常行。
                let mut stmt = c.prepare_cached(&format!("SELECT {effective},ifnull(dr,0)-ifnull(cr,0),
                    ifnull(z.amt,0),CASE WHEN k='J' THEN 1 WHEN link IS NOT NULL THEN {linked}
                    ELSE {covered} AND NOT EXISTS(SELECT 1 FROM entries j JOIN closing x ON x.id=j.id
                        WHERE j.k='J' AND j.v=entries.v AND j.day=entries.day AND j.code=entries.code AND x.amt<>0)
                    END FROM entries LEFT JOIN closing z ON z.id=coalesce(entries.link,entries.id)
                    WHERE {flows} AND {business} AND code=? AND p BETWEEN ? AND ?"))?;
                let mut rows = stmt.query(rusqlite::params![
                    code,
                    from,
                    if to % 100 == 12 { to + 87 } else { to }
                ])?;
                let mut amounts = Map::<String, Option<i128>>::new();
                while let Some(row) = rows.next()? {
                    let dims: String = row.get(0)?;
                    let net: i64 = row.get(1)?;
                    let removed: i64 = row.get(2)?;
                    if net == 0 && removed == 0 {
                        continue;
                    }
                    let amount = amounts.entry(dims).or_insert(Some(0));
                    if !row.get::<_, Option<bool>>(3)?.unwrap_or(false) || removed != 0 {
                        *amount = None;
                        f.warnings
                            .insert(format!("{code} 辅助分配或结转待核，未纳入细分"));
                    } else if let Some(total) = amount {
                        *total += i128::from(net);
                    }
                }
                let mut groups = Map::<(String, Vec<(String, String)>), (i128, Set<String>)>::new();
                for (dims, amount) in amounts {
                    let Some(amount) = amount else { continue };
                    for dim in ["产品", "项目"] {
                        let label = |s: &str| {
                            let mut values = crate::importer::dims::parts(s)
                                .filter_map(|x| x.split_once(':'))
                                .filter(|(k, v)| k.contains(dim) && !v.is_empty())
                                .map(|(k, v)| (k, crate::importer::dims::decode(v).into_owned()))
                                .collect::<Vec<_>>();
                            values.sort_unstable();
                            let name = if let [(k, v)] = values.as_slice() {
                                Some(if *k == dim {
                                    format!("{dim}：{v}")
                                } else {
                                    format!("{dim}：{k}:{v}")
                                })
                            } else if values.is_empty() {
                                None
                            } else {
                                Some(format!(
                                    "{dim}：{}",
                                    values
                                        .iter()
                                        .map(|(k, v)| format!("{k}:{v}"))
                                        .collect::<Vec<_>>()
                                        .join("；")
                                ))
                            }?;
                            Some((
                                name,
                                values
                                    .into_iter()
                                    .map(|(k, v)| (k.to_owned(), v))
                                    .collect::<Vec<_>>(),
                            ))
                        };
                        if let Some(key) = label(&dims) {
                            let group = groups.entry(key).or_default();
                            group.0 += amount;
                            group.1.insert(dims.clone());
                        }
                    }
                }
                for ((name, filters), (n, keys)) in groups {
                    let key = labels.label(name, &filters);
                    let prefix = key.split_once('：').unwrap().0;
                    *allocations
                        .entry((prefix.to_owned(), item.to_owned()))
                        .or_default() += n * i128::from(sign);
                    let label = format!(
                        "{}·{}",
                        key,
                        if item == "营业收入" {
                            "收入"
                        } else {
                            "成本"
                        }
                    );
                    let amount = money((n * sign as i128).try_into()?);
                    let id = g.input(&label, &amount);
                    g.0[id].sources.push(json!({"code":code,"item":item,"from":from,"to":to,"businessOnly":true,"dimFilters":filters,"auxKey":keys.first(),"auxKeys":keys,"exactAux":true,"aux":filters.iter().map(|(k,v)|format!("{k}:{v}")).collect::<Vec<_>>().join("；"),"amount":amount,"why":"按辅助维度细分，已扣除确认结转"}));
                    f.business.insert(key);
                    local.entry(label).or_default().push(id)
                }
            }
        }
        for (k, ids) in local {
            let id = if ids.len() == 1 {
                ids[0]
            } else {
                g.op(&k, "sum", &ids)
            };
            flows.entry(k).or_default().push(id)
        }
        for row in arr(&r["income"]) {
            let k = strv(&row[0]);
            f.bases.insert(k.into(), "营业收入".into());
            if cross
                && (!r["settings"]["forms"][k].is_null()
                    || k == "年初未分配收益" && y != p.from / 100
                    || (k == "年末未分配收益" || k.ends_with("·期末")) && y != p.to / 100)
            {
                continue;
            }
            let id = g.report_input(&r, k, k, strv(&row[1]), None);
            g.0[id].sources = source.get(k).cloned().unwrap_or_default();
            flows.entry(k.into()).or_default().push(id);
        }
        let mut opening = Map::<String, Vec<Value>>::new();
        for row in arr(&r["openingTrace"]) {
            opening
                .entry(strv(&row["item"]).into())
                .or_default()
                .push(row.clone());
        }
        for m in arr(&r["detail"]).iter().filter(|m| m["include"] == true) {
            let point = m["point"].as_i64().context("时点错误")?;
            if point != from - 1 && point != to {
                continue;
            }
            for key in ["source", "item"] {
                let row = json!({"item":m[key],"code":m["code"],"name":m["object"],"aux":m["aux"],"unassigned":m["unassigned"],"auxKey":m["auxKey"],"auxKeys":m["auxKeys"],"exactAux":m["exactAux"],"dimFilters":m["dimFilters"],"from":y*100+1,"to":point.max(y*100+1),"amount":m["amount"],"why":format!("{point} 重分类 {} → {}",strv(&m["source"]),strv(&m["item"]))});
                let map = if point == to {
                    &mut source
                } else {
                    &mut opening
                };
                map.entry(strv(&m[key]).into()).or_default().push(row);
            }
        }
        for row in arr(&r["balance"]) {
            let k = strv(&row[0]);
            f.points.insert(k.into());
            let kind = strv(&r["catalog"][k]["kind"]);
            let base = if kind == "负债"
                || k.ends_with("负债合计")
                || matches!(k, "已归属负债小计" | "待分配负债")
            {
                "负债合计"
            } else if kind == "权益"
                || matches!(k, "权益合计" | "已归属权益小计" | "待分配权益")
                || k.starts_with("其中")
            {
                "权益合计"
            } else {
                "资产合计"
            };
            f.bases.insert(k.into(), base.into());
            let cells = arr(row);
            for (label, x) in [
                (format!("期初{k}"), &cells[cells.len() - 2]),
                (k.to_owned(), &cells[cells.len() - 1]),
            ] {
                if label.starts_with("期初") && y != p.from / 100
                    || !label.starts_with("期初") && y != p.to / 100
                {
                    continue;
                }
                let point = if label.starts_with("期初") {
                    from - 1
                } else {
                    to
                };
                let id = g.report_input(&r, k, &label, strv(x), Some(point));
                g.0[id].sources = if label.starts_with("期初") {
                    &opening
                } else {
                    &source
                }
                .get(k)
                .cloned()
                .unwrap_or_default();
                f.ids.insert(label, id);
            }
        }
        if a["kind"] == 7 || a["batch"] == true {
            missing_revenue |= parties::revenue(&r).is_none();
            parties::collect(c, &mut f, g, &r, from, to, parties, a)?
        }
        if cross {
            presentation.extend_from_slice(arr(&r["presentationParts"]));
        }
        last = r;
    }
    for key in &changed {
        accounts.remove(key);
        flows.remove(key);
        f.warnings
            .insert(format!("{key} 跨年名称、项目或方向不同，不合并该编码取数"));
    }
    if missing_revenue {
        for row in f.parties.values_mut() {
            row[3] = 0;
        }
    }
    f.ids.extend(accounts);
    for (key, mut ids) in flows {
        if ids.iter().any(|&i| g.0[i].state != State::无业务) {
            ids.retain(|&i| g.0[i].state != State::无业务);
        }
        let id = if ids.len() == 1 {
            ids[0]
        } else {
            g.op(&key, "sum", &ids)
        };
        f.ids.insert(key, id);
    }
    for dim in ["项目", "产品"] {
        if !allocations.keys().any(|(d, _)| d == dim) {
            continue;
        }
        for item in ["营业收入", "营业成本"] {
            let total = allocations
                .get(&(dim.into(), item.into()))
                .copied()
                .unwrap_or(0);
            if g.0[f.id(item)]
                .value
                .is_some_and(|x| (x - total as f64 / 10000.).abs() >= 0.00005)
            {
                f.incomplete_dims.insert(format!("{dim}："));
                f.warnings.insert(format!(
                    "{dim}分摊不完整，{item}与已归属金额不符，该维度毛利和毛利率留空"
                ));
            }
        }
    }
    for item in FEES.into_iter().chain(["营业收入", "营业成本"]) {
        let ids = businesses
            .iter()
            .filter(|(_, k)| *k == item)
            .map(|(k, _)| f.id(k))
            .collect::<Vec<_>>();
        if !ids.is_empty() {
            bind(g, f.id(item), "sum", ids)
        }
    }
    for k in ["其中：利息费用", "利息费用"] {
        if f.id(k) != 0 {
            f.ids.insert("利息支出".into(), f.id(k));
            break;
        }
    }
    // 自定义项目可能是比例或时点数，须以区间汇总后的取数重新计算。
    if cross && !same_forms {
        f.warnings
            .insert("跨年自定义公式不一致，相关项目留空".into());
    } else if cross
        && last["settings"]["forms"]
            .as_object()
            .is_some_and(|m| !m.is_empty())
    {
        let forms = serde_json::from_value(last["settings"]["forms"].clone())?;
        let mut base = Map::new();
        for (key, &id) in &f.ids {
            if let Some(value) = g.0[id].value.filter(|_| !g.0[id].unsafe_num) {
                base.insert(key.clone(), reports::val(&format!("{value:.4}"))?);
            }
        }
        let (values, notices) = reports::formula::checked(&forms, &base)?;
        f.warnings.extend(notices);
        for (k, n) in values {
            f.ids.insert(k.clone(), g.input(&k, &money(n)));
        }
    }
    if cross {
        Arc::make_mut(&mut last)["presentationParts"] = Value::Array(presentation);
    }
    connect(g, &mut f.ids, &last, same_forms)?;
    for k in ["资产合计", "权益合计", "负债合计"] {
        let key = format!("期初{k}");
        let ids = f
            .ids
            .iter()
            .filter(|(s, _)| {
                s.strip_prefix("期初")
                    .is_some_and(|t| last["catalog"][t]["kind"] == k.trim_end_matches("合计"))
            })
            .map(|(_, i)| *i)
            .collect();
        bind(g, f.id(&key), "sum", ids)
    }
    let amounts = FEES
        .iter()
        .map(|k| f.id(k))
        .filter(|&id| id != 0 && g.0[id].state != State::无业务)
        .collect::<Vec<_>>();
    if !amounts.is_empty() {
        f.ids
            .insert("期间费用合计".into(), g.op("期间费用合计", "sum", &amounts));
    }
    f.derive(g, p);
    if let Some(n) = g.0[f.id("平衡差额")].value {
        if n != 0. {
            f.info
                .insert(format!("资产负债差额 {n} 元，分析结果待复核"));
        }
    }
    if !p.ok {
        f.info
            .insert("按已有资料列示，期间发生额缺少起止依据时不年化".into());
    }
    f.info.extend(f.warnings.iter().cloned());
    Ok(f)
}
fn bind(g: &mut Graph, id: Id, op: &str, mut ids: Vec<Id>) {
    if id == 0 || g.0[id].value.is_none() {
        return;
    }
    ids.retain(|&i| i != 0 && g.0[i].state != State::无业务);
    if ids.iter().any(|&i| g.0[i].value.is_none()) {
        return;
    }
    if ids.is_empty() || ids.contains(&id) {
        return;
    }
    let vals = ids
        .iter()
        .map(|&i| g.0[i].value.unwrap())
        .collect::<Vec<_>>();
    if calc(op, &vals).is_some_and(|n| (n - g.0[id].value.unwrap()).abs() < 0.00005) {
        if op == "sum" && ids.len() > 100 {
            ids = ids
                .chunks(100)
                .map(|part| g.op("分组合计", "sum", part))
                .collect()
        }
        g.0[id].op = op.into();
        g.0[id].unsafe_num |= ids.iter().any(|&i| g.0[i].unsafe_num);
        g.0[id].deps = ids;
    }
}
fn connect(g: &mut Graph, ids: &mut Map<String, Id>, r: &Value, custom: bool) -> Result<()> {
    if let (Some(&debt), Some(&equity)) = (ids.get("负债合计"), ids.get("权益合计")) {
        let total = "负债和权益合计";
        ids.insert(total.into(), g.op(total, "sum", &[debt, equity]));
    }
    let get = |k: &str| ids.get(k).copied().unwrap_or(0);
    for kind in ["资产", "负债", "权益"] {
        for prefix in ["流动", "非流动", ""] {
            let name = format!("{prefix}{kind}合计");
            let deps = ids
                .iter()
                .filter(|(k, _)| {
                    r["catalog"][*k]["kind"] == kind
                        && (prefix.is_empty() || reports::current(k) == (prefix == "流动"))
                })
                .map(|(_, i)| *i)
                .collect();
            bind(g, get(&name), "sum", deps)
        }
    }
    let debt = get("负债和权益合计");
    bind(g, get("平衡差额"), "sub", vec![get("资产合计"), debt]);
    for k in ["营业利润", "利润总额", "净利润", "本年净收益", "收支净额"] {
        if get(k) == 0 {
            continue;
        }
        let mut dep = vec![];
        for (item, &id) in ids.iter() {
            let rule = &r["catalog"][item];
            if !matches!(rule["kind"].as_str(), Some("收入" | "费用"))
                || g.0[id].value.is_none()
                || item == "所得税费用" && matches!(k, "营业利润" | "利润总额")
                || k == "营业利润" && matches!(item.as_str(), "营业外收入" | "营业外支出")
            {
                continue;
            }
            let sign = r["accounts"]
                .as_object()
                .and_then(|m| m.values().find(|x| x["item"] == *item))
                .map(|x| &x["add"])
                .unwrap_or(&rule["add"]);
            if sign == 1 {
                dep.push(id)
            } else if sign == -1 {
                dep.push(g.op("减项", "neg", &[id]))
            }
        }
        bind(g, get(k), "sum", dep);
    }
    for (k, plus, minus) in [
        ("利息净收入", "利息收入", "利息支出"),
        ("手续费及佣金净收入", "手续费及佣金收入", "手续费及佣金支出"),
    ] {
        let minus = g.op("减项", "neg", &[get(minus)]);
        bind(g, get(k), "sum", vec![get(plus), minus])
    }
    if get("经营利润") != 0 {
        // 单一归属直接引用表内项目。混合归属由同一批分项分别驱动项目和列报类别。
        let mut items = Map::<&str, Vec<&Value>>::new();
        for part in arr(&r["presentationParts"]) {
            items.entry(strv(&part["item"])).or_default().push(part);
        }
        let mut groups = Map::<&str, Vec<Id>>::new();
        for (item, parts) in items {
            let first = parts[0];
            let mixed = parts
                .iter()
                .any(|p| p["category"] != first["category"] || p["sign"] != first["sign"]);
            let mut detail = vec![];
            for part in parts {
                let category = strv(&part["category"]);
                let id = if mixed {
                    let name = format!("{item} · {category} · 科目:{}", strv(&part["code"]));
                    let id = g.input(&name, strv(&part["amount"]));
                    if let Some(key) = part["disclosure"].as_str() {
                        let disclosure = if part["disclosureSign"] == -1 {
                            g.op("披露方向", "neg", &[id])
                        } else {
                            id
                        };
                        groups.entry(key).or_default().push(disclosure);
                    }
                    detail.push(id);
                    id
                } else {
                    get(item)
                };
                if id != 0 {
                    let signed = if part["sign"] == -1 {
                        g.op("减项", "neg", &[id])
                    } else {
                        id
                    };
                    groups.entry(category).or_default().push(signed);
                }
                if !mixed {
                    break;
                }
            }
            if mixed {
                bind(g, get(item), "sum", detail)
            }
        }
        for (category, deps) in groups {
            bind(g, get(category), "sum", deps)
        }
    }
    for (kind, total) in [("收入", "收入合计"), ("费用", "费用合计")] {
        if get(total) != 0 {
            let deps = ids
                .iter()
                .filter(|(k, _)| r["catalog"][*k]["kind"] == kind)
                .map(|(_, id)| *id)
                .collect();
            bind(g, get(total), "sum", deps)
        }
    }
    if get("收入合计") != 0 && get("费用合计") != 0 {
        bind(
            g,
            get("收支净额"),
            "sub",
            vec![get("收入合计"), get("费用合计")],
        )
    }
    for &(name, parts) in reports::SUBTOTALS.iter().chain(
        [
            ("本年净收益", &[("收益总额", 1), ("所得税费用", -1)][..]),
            ("经营利润", &[("经营类别", 1)][..]),
            ("经营及投资利润", &[("经营利润", 1), ("投资类别", 1)]),
            (
                "持续经营利润",
                &[("经营及投资利润", 1), ("筹资类别", 1), ("所得税费用类", 1)],
            ),
            (
                "年末未分配收益",
                &[
                    ("年初未分配收益", 1),
                    ("本年净收益", 1),
                    ("其他转入及分配净额", 1),
                ],
            ),
        ]
        .iter(),
    ) {
        if get(name) != 0 {
            let deps = parts
                .iter()
                .map(|&(k, sign)| {
                    if sign == 1 {
                        get(k)
                    } else {
                        let id = get(k);
                        if id == 0 || g.0[id].state == State::无业务 {
                            0
                        } else {
                            g.op("减项", "neg", &[id])
                        }
                    }
                })
                .collect();
            bind(g, get(name), "sum", deps)
        }
    }
    if custom {
        if let Some(forms) = r["settings"]["forms"].as_object() {
            for (k, v) in forms {
                let id = get(k);
                if id == 0 {
                    continue;
                }
                let mut deps = vec![];
                let op = reports::formula::export_expr(strv(v), |key| {
                    let i = deps.len();
                    deps.push(get(key));
                    format!("@{i}@")
                })?;
                let safe = reports::formula::excel_safe(strv(v), |key| {
                    let n = &g.0[get(key)];
                    crate::importer::parse::amount(&n.raw).ok().flatten()
                });
                g.0[id].deps = deps;
                if safe && !g.0[id].deps.iter().any(|&i| g.0[i].unsafe_num) {
                    g.0[id].op = op;
                } else if g.0[id].value.is_some() {
                    g.0[id].reason = "Excel 精度保护，保留程序值，不联动重算".into();
                    g.0[id].op.clear();
                }
            }
        }
    }
    Ok(())
}

pub use sheets::{Sheet, Suite};
pub fn report_period(c: &Connection, a: &Value) -> Result<Period> {
    let from = a["from"].as_i64().context("起始月份")?;
    let to = a["to"].as_i64().context("截止月份")?;
    sheets::coverage(c)?.1.period(from, to, false)
}
pub fn settings(c: &Connection, a: &Value) -> Result<Value> {
    let tx = c.unchecked_transaction()?;
    let raw = db::setting(&tx, "财务分析")?;
    let mut prefs: Value = if raw.is_empty() {
        json!({})
    } else {
        serde_json::from_str(&raw)?
    };
    let rev = prefs["baseRev"].as_u64().unwrap_or(0);
    prefs["baseRev"] = json!(rev);
    if a["save"] == true {
        ensure!(
            a.get("baseRev").is_none() || a["baseRev"] == rev,
            "分析偏好版本冲突，请刷新后重试"
        );
        group_accounts(a)?;
        if !arr(&a["aliases"]).is_empty() {
            parties::validate(
                arr(&parties::directory(&tx)?["objects"]),
                arr(&a["aliases"]),
                &db::setting(&tx, "账簿")?,
            )?;
        }
        for (key, value) in a.as_object().context("偏好格式无效")? {
            if !matches!(key.as_str(), "save" | "baseRev" | "tabId") {
                prefs[key] = value.clone();
            }
        }
        prefs["baseRev"] = json!(rev + 1);
        db::put(&tx, "财务分析", &prefs.to_string())?;
        if a.get("aliases").is_some() {
            db::audit::refresh_where(&tx, "dims!=''")?;
        }
    }
    tx.commit()?;
    Ok(prefs)
}
pub use parties::import;
pub fn check_aliases(c: &Connection) -> Result<()> {
    let raw = db::setting(c, "财务分析")?;
    if raw.is_empty() {
        return Ok(());
    }
    let mut prefs: Value = serde_json::from_str(&raw)?;
    let aliases = arr(&prefs["aliases"]);
    if aliases.is_empty() {
        return Ok(());
    }
    let dir = parties::directory(c)?;
    let (_, invalid) = resolved_aliases(arr(&dir["objects"]), aliases, &db::setting(c, "账簿")?);
    if invalid.is_empty() {
        return Ok(());
    }
    c.execute("INSERT INTO pending(kind,original_key,summary,reason) VALUES('客商合并规则','财务分析',?,'来源缺失或归并冲突，受影响规则已停用')",[raw])?;
    prefs["aliases"] = json!(aliases
        .iter()
        .enumerate()
        .filter(|(i, _)| invalid.binary_search(&(i + 1)).is_err())
        .map(|(_, r)| r)
        .collect::<Vec<_>>());
    db::put(c, "财务分析", &prefs.to_string())?;
    Ok(())
}

fn resolved_aliases(
    objects: &[Value],
    aliases: &[Value],
    book: &str,
) -> (parties::Aliases, Vec<usize>) {
    if aliases.is_empty() {
        return Default::default();
    }
    let mut index = Map::<_, Vec<&Value>>::new();
    for obj in objects {
        for k in ["code", "name"] {
            let v = strv(&obj[k]);
            if !v.is_empty() {
                index.entry((k, v)).or_default().push(obj);
            }
        }
    }
    // 只停用无效行及冲突双方，保留其余独立规则和原配置。
    let mut invalid = Set::new();
    let mut owners = Map::new();
    let mut labels = Map::<&str, Set<&str>>::new();
    for (i, row) in aliases.iter().enumerate() {
        let k = if strv(&row["code"]).is_empty() {
            "name"
        } else {
            "code"
        };
        let candidates = index
            .get(&(k, strv(&row[k])))
            .map(Vec::as_slice)
            .unwrap_or_default();
        if let Ok(keys) = parties::validate(candidates, std::slice::from_ref(row), book) {
            for k in keys.into_keys() {
                if let Some(j) = owners.insert(k, i) {
                    invalid.extend([j, i]);
                }
            }
            labels
                .entry(strv(&row["id"]))
                .or_default()
                .insert(strv(&row["label"]));
        } else {
            invalid.insert(i);
        }
    }
    for (i, r) in aliases.iter().enumerate() {
        if labels
            .get(strv(&r["id"]))
            .is_some_and(|names| names.len() > 1)
        {
            invalid.insert(i);
        }
    }
    let valid = owners
        .into_iter()
        .filter(|(_, i)| !invalid.contains(i))
        .map(|(k, i)| {
            (
                k,
                (
                    strv(&aliases[i]["id"]).to_owned(),
                    strv(&aliases[i]["label"]).to_owned(),
                ),
            )
        })
        .collect();
    (valid, invalid.into_iter().map(|i| i + 1).collect())
}

pub fn active_aliases(c: &Connection) -> Result<(parties::Aliases, Vec<usize>)> {
    let raw = db::setting(c, "财务分析")?;
    if raw.is_empty() {
        return Ok(Default::default());
    }
    let prefs: Value = serde_json::from_str(&raw)?;
    let rows = arr(&prefs["aliases"]);
    if rows.is_empty() {
        return Ok(Default::default());
    }
    Ok(resolved_aliases(
        arr(&parties::directory(c)?["objects"]),
        rows,
        &db::setting(c, "账簿")?,
    ))
}
