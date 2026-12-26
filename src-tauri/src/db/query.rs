use super::{audit::sets, balance};
use anyhow::{ensure, Result};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

#[derive(Default, Clone, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Query {
    pub page: String,
    pub from: i64,
    pub to: i64,
    pub start: String,
    pub end: String,
    pub code: String,
    pub search: String,
    pub aux: String,
    pub number: String,
    pub include: String,
    pub exclude: String,
    pub side: String,
    pub low: String,
    pub high: String,
    pub voucher: String,
    pub direct: bool,
    pub full: bool,
    pub level: usize,
    pub expand: Vec<String>,
    pub zero: bool,
    pub idle: bool,
    pub sort: Vec<(usize, bool)>,
}
pub fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''").replace('\0', ""))
}
pub fn money(x: i64) -> String {
    let n = x.unsigned_abs();
    let mut s = format!(
        "{}{}.{:04}",
        if x < 0 { "-" } else { "" },
        n / 10000,
        n % 10000
    );
    if s.ends_with("00") {
        s.truncate(s.len() - 2)
    }
    s
}
pub fn numeric(s: &str) -> bool {
    [
        "科目级次",
        "数量",
        "单价",
        "借方金额",
        "贷方金额",
        "借方发生",
        "贷方发生",
        "期初余额",
        "期末余额",
        "逐笔余额",
        "结转净额",
        "借方合计",
        "贷方合计",
    ]
    .contains(&s)
}
#[derive(Default)]
pub struct Table {
    pub cols: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub ids: Vec<(i64, Option<i64>)>,
    pub dr: i128,
    pub cr: i128,
    pub opening: Option<i64>,
    pub note: String,
    pub lines: bool,
    pub pairs: Option<usize>,
}
impl Table {
    pub fn small(cols: &str) -> Self {
        Self {
            cols: cols.split('|').map(str::to_owned).collect(),
            ..Default::default()
        }
    }
    pub fn len(&self) -> usize {
        if let Some(n) = self.pairs {
            return n;
        }
        if self.lines {
            self.ids.len()
        } else {
            self.rows.len()
        }
    }
    pub fn info(&self) -> Value {
        json!({"count":self.len(),"cols":self.cols,"debit":self.dr as f64/10000.,"credit":self.cr as f64/10000.,"open":self.opening.map(|v|v as f64/10000.),"note":self.note,"lines":self.lines})
    }
    pub fn sort(&mut self, q: &Query) {
        for &(i, desc) in q.sort.iter().rev() {
            if i >= self.cols.len() {
                continue;
            }
            let num = numeric(&self.cols[i]);
            self.rows.sort_by(|a, b| {
                let ord = if num {
                    a[i].parse::<f64>()
                        .unwrap_or(0.)
                        .total_cmp(&b[i].parse().unwrap_or(0.))
                } else {
                    a[i].cmp(&b[i])
                };
                if desc {
                    ord.reverse()
                } else {
                    ord
                }
            })
        }
    }
    pub fn read(&self, c: &Connection, start: usize, limit: usize) -> Result<Vec<Vec<String>>> {
        ensure!(limit <= 8192 && start <= self.len(), "读取范围无效");
        let end = (start + limit).min(self.len());
        if self.pairs.is_some() {
            let mut rows=sets(c,&format!("SELECT * FROM export_pairs WHERE rowid>{start} AND rowid<={end} ORDER BY rowid"))?;
            for r in &mut rows {
                for x in &mut r[10..13] {
                    *x = money(x.parse()?)
                }
            }
            return Ok(rows);
        }
        if !self.lines {
            return Ok(self.rows[start..end].to_vec());
        }
        let ids = &self.ids[start..end];
        let mut st=c.prepare_cached("SELECT e.day,e.word,e.no,e.code,e.name,e.memo,e.dims,e.dr,e.cr,e.p,e.main,e.party,e.qty,e.unit,e.price,e.fx,s.file,s.sheet,e.line,e.id,e.v,e.src,e.extra,e.link,
 EXISTS(SELECT 1 FROM marks WHERE kind='分录' AND key=CAST(coalesce(e.link,e.id) AS TEXT)),EXISTS(SELECT 1 FROM marks WHERE kind='凭证' AND key=e.v),e.rawp FROM entries e JOIN sources s ON s.id=e.src WHERE e.id=?")?;
        let mut out = Vec::with_capacity(ids.len());
        for (id, run) in ids {
            let mut row = st.query_row([id], |r| {
                let t = |i: usize| r.get::<_, String>(i);
                let n = |i: usize| r.get::<_, i64>(i);
                let amount = |i: usize| {
                    r.get::<_, Option<i64>>(i)
                        .map(|a| a.map(money).unwrap_or_default())
                };
                let mut dims = t(6)?;
                let extra = t(22)?;
                if !extra.is_empty() && extra != dims {
                    let from = if r.get::<_, Option<i64>>(23)?.is_some() {
                        "主账"
                    } else {
                        "辅助账"
                    };
                    dims.push_str(&format!(" 【{from} {extra}】"))
                }
                let word = t(1)?;
                let p = n(9)?;
                Ok(vec![
                    t(0)?,
                    if word.is_empty() {
                        t(2)?
                    } else {
                        format!("{word}-{}", t(2)?)
                    },
                    t(3)?,
                    t(4)?,
                    t(5)?,
                    dims,
                    amount(7)?,
                    amount(8)?,
                    balance::dir(*run),
                    balance::abs(*run),
                    t(26)?,
                    t(10)?,
                    t(11)?,
                    t(12)?,
                    t(13)?,
                    t(14)?,
                    t(15)?,
                    t(16)?,
                    t(17)?,
                    n(18)?.to_string(),
                    if n(24)? != 0 { "☑" } else { "☐" }.into(),
                    if n(25)? != 0 { "☑" } else { "☐" }.into(),
                    if p % 100 > 12 {
                        "含调整期数据"
                    } else {
                        ""
                    }
                    .into(),
                    r.get::<_, Option<i64>>(23)?.unwrap_or(*id).to_string(),
                    t(20)?,
                    n(21)?.to_string(),
                ])
            })?;
            if self.cols.len() > 23 {
                row.insert(23, super::setting(c, "单位")?);
                row.insert(24, super::setting(c, "账簿")?);
            }
            out.push(row);
        }
        Ok(out)
    }
}
pub fn candidates(c: &Connection, no: &str, key: &str, step: i64) -> Result<Vec<Vec<String>>> {
    let mut sql = "SELECT v,rawp,word,no,day FROM entries WHERE k='J'".to_owned();
    if !key.is_empty() && step != 0 {
        let sign = if step < 0 { "<" } else { ">" };
        let order = if step < 0 { "DESC" } else { "ASC" };
        sql+=&format!(" AND (p,rawp,word,no) {sign} (SELECT p,rawp,word,no FROM entries WHERE k='J' AND v={} LIMIT 1) ORDER BY p {order},rawp {order},word {order},no {order} LIMIT 1",quote(key));
    } else {
        sql += &format!(
            " AND (no={0} OR word||'-'||no={0}) GROUP BY v ORDER BY p,rawp,word,no",
            quote(no)
        );
    }
    sets(c, &sql)
}
pub fn query(c: &Connection, q: &Query) -> Result<Table> {
    let mut rules = vec![];
    if q.from > 0 {
        rules.push(format!("p>={}", q.from))
    }
    if q.to > 0 {
        rules.push(format!(
            "p<={}",
            q.to + if q.to % 100 == 12 { 87 } else { 0 }
        ))
    }
    let period = rules.join(" AND ");
    ensure!(
        q.from == 0 || q.to == 0 || q.from <= q.to,
        "起始月份不能晚于截止月份"
    );
    if q.page == "体检" {
        let mut t = Table::small(
            "原始期间|检查项目|结果与差异|科目编码|凭证标识|源表号|行号|来源文件|工作表",
        );
        t.rows=sets(c,&format!("SELECT rawp,item,result,code,v,src,line,s.file,s.sheet FROM issues LEFT JOIN sources s ON s.id=src WHERE {} ORDER BY result='相符',p,item",if period.is_empty(){"1"}else{&period}))?;
        if balance::enabled(c)? && super::audit::journal_only(c)? {
            t.rows.insert(
                0,
                vec![
                    "".into(),
                    "余额来源".into(),
                    format!("{}，未与原余额表核对", balance::SOURCE),
                    "".into(),
                    "".into(),
                    "".into(),
                    "".into(),
                    "".into(),
                    "".into(),
                ],
            );
        }
        t.rows.extend(sets(
            c,
            "SELECT '',kind||CASE WHEN kind IN ('分录','凭证') THEN '勾选待核' ELSE '待核' END,reason||summary,'','','','','','' FROM pending",
        )?);
        t.rows.retain(|r| {
            r.join(" ").contains(&q.search)
                && r[2].contains(&q.include)
                && (q.exclude.is_empty() || !r[2].contains(&q.exclude))
        });
        t.sort(q);
        return Ok(t);
    }
    if q.page == "余额" || q.page == "辅助余额" {
        return balance::build(c, q, q.page == "辅助余额");
    }
    let is_aux = q.page == "辅助明细";
    let detail = is_aux || q.page == "明细";
    rules.push(if is_aux{"(k='A' OR k='J' AND dims!='' AND NOT EXISTS(SELECT 1 FROM entries a WHERE a.link=entries.id))"}else{"k='J'"}.into());
    if !q.code.is_empty() {
        let prefix = format!("code>{0} AND code<{0}||char(1114111)", quote(&q.code));
        if !is_aux
            && !c.query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM flows WHERE {prefix})"),
                [],
                |r| r.get::<_, bool>(0),
            )?
        {
            rules.push(format!("code={}", quote(&q.code)))
        } else {
            rules.push(format!(
                "code>={0} AND code<{0}||char(1114111)",
                quote(&q.code)
            ))
        }
    }
    for s in q.aux.split_whitespace() {
        rules.push(format!(
            "instr(dims||' '||CASE WHEN k='A' AND extra LIKE '冲突 %' THEN '' ELSE extra END,{})>0",
            quote(s)
        ))
    }
    let scope = rules.join(" AND ");
    let mut t=Table::small("记账日期|凭证字号|科目编码|科目名称|摘要|辅助项目|借方金额|贷方金额|方向|逐笔余额|原始期间|主维度|往来对象|数量|单位|单价|原币及汇率|来源文件|工作表|行号|分录|整张|说明");
    t.lines = true;
    let mut running = HashMap::new();
    if detail {
        let mut base = q.clone();
        base.search.clear();
        base.level = usize::MAX;
        base.zero = false;
        base.idle = false;
        base.sort.clear();
        let (from, to) = balance::bounds(c, &base)?;
        let has_balance = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM entries WHERE k=? LIMIT 1)",
            [if is_aux { "H" } else { "B" }],
            |r| r.get::<_, bool>(0),
        )?;
        if has_balance || balance::enabled(c)? {
            // 逐年重取期初，优先保留原账衔接差异，并应用损益清零和跨年滚存。
            for year in from / 100..=to / 100 {
                base.from = from.max(year * 100 + 1);
                base.to = to.min(year * 100 + 12);
                let balances = balance::build(c, &base, is_aux)?;
                if balances
                    .rows
                    .iter()
                    .any(|r| r[13].contains(balance::SOURCE))
                {
                    t.note = balance::SOURCE.into();
                }
                let mut begin = (!balances.rows.is_empty()).then_some(0i64);
                for (i, row) in balances.rows.iter().enumerate() {
                    if !is_aux
                        && balances
                            .rows
                            .get(i + 1)
                            .is_some_and(|b| b[0].starts_with(&row[0]))
                    {
                        continue;
                    }
                    let val = crate::reports::signed(row, 4)?;
                    begin = begin.and_then(|b| b.checked_add(val?));
                }
                if base.from == from {
                    t.opening = begin;
                }
                let Some(mut v) = begin else {
                    t.note = "缺少有效期初，对应年度逐笔余额留空".into();
                    continue;
                };
                let mut st = c.prepare(&format!(
                    "SELECT id,dr,cr FROM entries WHERE {scope} AND p BETWEEN ? AND ? ORDER BY p,rawp,day,id"
                ))?;
                let mut rows = st.query([year * 100 + 1, year * 100 + 99])?;
                while let Some(r) = rows.next()? {
                    let dr = r.get::<_, Option<i64>>(1)?.unwrap_or(0);
                    let cr = r.get::<_, Option<i64>>(2)?.unwrap_or(0);
                    v = v
                        .checked_add(dr)
                        .and_then(|x| x.checked_sub(cr))
                        .ok_or_else(|| anyhow::anyhow!("余额超限"))?;
                    running.insert(r.get::<_, i64>(0)?, v);
                }
            }
        } else {
            t.note = "缺少有效期初，逐笔余额留空".into()
        }
    }
    for (col, op, s) in [("day", ">=", &q.start), ("day", "<=", &q.end)] {
        if !s.is_empty() {
            rules.push(format!("{col}{op}{}", quote(s)))
        }
    }
    for (col, s) in [
        ("word||'-'||no", &q.number),
        ("code||' '||name", &q.search),
        ("memo", &q.include),
    ] {
        if !s.is_empty() {
            rules.push(format!("instr({col},{})>0", quote(s)))
        }
    }
    if !q.exclude.is_empty() {
        rules.push(format!("instr(memo,{})=0", quote(&q.exclude)))
    }
    if q.side == "借" {
        rules.push("dr!=0".into())
    }
    if q.side == "贷" {
        rules.push("cr!=0".into())
    }
    for (op, v) in [(">=", &q.low), ("<=", &q.high)] {
        if let Some(n) = crate::importer::parse::amount(v)? {
            rules.push(format!("coalesce(nullif(dr,0),cr,0){op}{n}"))
        }
    }
    if q.page == "凭证" {
        rules = vec![format!("k='J' AND v={}", quote(&q.voucher))]
    }
    if q.page == "分录清单" {
        rules.push("id IN (SELECT CAST(key AS INTEGER) FROM marks WHERE kind='分录')".into())
    }
    if q.page == "凭证清单" {
        let mut list = Table::small(
            "记账日期|凭证字号|原始期间|勾选来源|摘要|分录数|借方合计|贷方合计|凭证标识|单位|账簿",
        );
        let marked = if q.direct {
            "SELECT key FROM marks WHERE kind='凭证'"
        } else {
            "SELECT key FROM marks WHERE kind='凭证' UNION SELECT v FROM entries WHERE id IN (SELECT CAST(key AS INTEGER) FROM marks WHERE kind='分录')"
        };
        let sql=format!("SELECT day,CASE WHEN word='' THEN no ELSE word||'-'||no END,rawp,CASE WHEN v IN (SELECT key FROM marks WHERE kind='凭证') THEN '直接勾选' ELSE '涉及分录' END,group_concat(memo,' / '),count(*),coalesce(sum(dr),0),coalesce(sum(cr),0),v,(SELECT value FROM config WHERE key='单位'),(SELECT value FROM config WHERE key='账簿') FROM entries WHERE k='J' AND v IN (SELECT v FROM entries WHERE v IN ({marked}) AND {}) GROUP BY v ORDER BY p,day,min(id)",rules.join(" AND "));
        list.rows = sets(c, &sql)?;
        for r in &mut list.rows {
            for j in [6, 7] {
                let v = r[j].parse::<i64>()?;
                if j == 6 {
                    list.dr += v as i128
                } else {
                    list.cr += v as i128
                }
                r[j] = money(v)
            }
        }
        list.sort(q);
        return Ok(list);
    }
    let cols = [
        "day",
        "word||no",
        "code",
        "name",
        "memo",
        "dims",
        "dr",
        "cr",
        "",
        "",
        "p",
        "main",
        "party",
        "CAST(qty AS REAL)",
        "unit",
        "CAST(price AS REAL)",
        "fx",
        "src",
        "src",
        "line",
    ];
    let mut order = vec![];
    for &(j, desc) in &q.sort {
        if let Some(s) = cols.get(j).filter(|s| !s.is_empty()) {
            let direction = if desc { "DESC" } else { "ASC" };
            order.push(format!("{s} {direction}"));
            if *s == "p" {
                order.push(format!("rawp {direction}"))
            }
        }
    }
    if detail && order.is_empty() {
        order.push("p,rawp,day".into())
    }
    order.push("id".into());
    let hint = if q.code.is_empty()
        && q.from == 0
        && q.to == 0
        && matches!(q.page.as_str(), "序时账" | "明细")
    {
        "NOT INDEXED"
    } else {
        ""
    };
    // 大范围序时账按行号分段，借贷金额和日期按原列排序，末键保持原行顺序。
    if hint != ""
        && !detail
        && !q.sort.is_empty()
        && q.sort.iter().all(|(j, _)| matches!(j, 0 | 6 | 7 | 10))
        && (!q.sort.iter().any(|(j, _)| *j == 10)
            || !c.query_row(
                "SELECT EXISTS(SELECT 1 FROM flows WHERE p%100=99)",
                [],
                |r| r.get::<_, bool>(0),
            )?)
    {
        let n = super::resources::budget().workers;
        let max = c.query_row("SELECT ifnull(max(id),0) FROM entries", [], |r| {
            r.get::<_, i64>(0)
        })?;
        if max >= 100000 && n > 1 && max as usize / 4096 < super::resources::budget().free {
            type Key = (i64, Option<i64>, Option<i64>, i64, Option<String>);
            let cmp = |a: &Key, b: &Key| {
                for &(j, desc) in &q.sort {
                    let ord = match j {
                        0 => a.4.cmp(&b.4),
                        6 => a.1.cmp(&b.1),
                        7 => a.2.cmp(&b.2),
                        _ => a.3.cmp(&b.3),
                    };
                    if !ord.is_eq() {
                        return if desc { ord.reverse() } else { ord };
                    }
                }
                a.0.cmp(&b.0)
            };
            let sql = format!(
                "SELECT id,dr,cr,p,day FROM entries NOT INDEXED WHERE id>? AND id<=? AND {}",
                rules.join(" AND ")
            );
            let ranges = (0..n as i64)
                .map(|i| (max * i / n as i64, max * (i + 1) / n as i64))
                .collect::<Vec<_>>();
            if let Some(parts) = super::resources::parallel_read(c, &ranges, |db, part| {
                let mut st = db.prepare(&sql)?;
                let mut out = Vec::new();
                let mut dr = 0i128;
                let mut cr = 0i128;
                let mut adj = false;
                for &(a, b) in part {
                    let mut rows = st.query([a, b])?;
                    while let Some(r) = rows.next()? {
                        dr += r.get::<_, Option<i64>>(1)?.unwrap_or_default() as i128;
                        cr += r.get::<_, Option<i64>>(2)?.unwrap_or_default() as i128;
                        adj |= r.get::<_, i64>(3)? % 100 > 12;
                        out.push((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?));
                    }
                }
                out.sort_unstable_by(cmp);
                Ok((out, dr, cr, adj))
            })? {
                let mut all = Vec::new();
                let mut adjust = false;
                for (mut keys, dr, cr, adj) in parts {
                    t.dr += dr;
                    t.cr += cr;
                    adjust |= adj;
                    all.append(&mut keys);
                }
                if adjust {
                    t.note.push_str(" 含调整期数据")
                }
                all.sort_by(cmp);
                t.ids = all.into_iter().map(|row| (row.0, None)).collect();
                return Ok(t);
            }
        }
    }
    let mut st = c.prepare(&format!(
        "SELECT id,dr,cr,p FROM entries {hint} WHERE {} ORDER BY {}",
        rules.join(" AND "),
        order.join(",")
    ))?;
    let mut rows = st.query([])?;
    let mut adjust = false;
    while let Some(r) = rows.next()? {
        let id = r.get(0)?;
        t.ids.push((id, running.get(&id).copied()));
        t.dr += r.get::<_, Option<i64>>(1)?.unwrap_or(0) as i128;
        t.cr += r.get::<_, Option<i64>>(2)?.unwrap_or(0) as i128;
        adjust |= r.get::<_, i64>(3)? % 100 > 12;
    }
    if adjust {
        t.note.push_str(" 含调整期数据")
    }
    if q.page == "凭证" && !q.voucher.is_empty() && t.ids.is_empty() {
        t.note = "没有匹配的主账凭证，请核对辅助账来源".into()
    }
    if q.page == "分录清单" {
        t.cols.extend(["核算单位".to_string(), "账簿".to_string()])
    }
    Ok(t)
}
pub fn whole(c: &Connection, t: &Table, indices: impl Iterator<Item = usize>) -> Result<Table> {
    let mut keys = HashSet::new();
    let mut result = Table {
        cols: t.cols.clone(),
        lines: true,
        ..Default::default()
    };
    let mut key = c.prepare("SELECT v FROM entries WHERE id=?")?;
    let mut ids = c.prepare("SELECT id FROM entries WHERE k='J' AND v=? ORDER BY id")?;
    for i in indices {
        let v: String = if t.lines {
            key.query_row([t.ids[i].0], |r| r.get(0))?
        } else {
            t.rows[i][8].clone()
        };
        if keys.insert(v.clone()) {
            let mut found = false;
            for id in ids.query_map(params![v], |r| r.get(0))? {
                found = true;
                result.ids.push((id?, None));
            }
            ensure!(found, "辅助记录未匹配主账凭证")
        }
    }
    Ok(result)
}
