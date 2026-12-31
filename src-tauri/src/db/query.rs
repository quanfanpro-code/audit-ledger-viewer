use super::{audit::sets, balance};
use crate::importer::dims;
use anyhow::{ensure, Result};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

#[derive(Default, Clone, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Query {
    #[serde(alias = "tabId")]
    pub tab_id: String,
    #[serde(alias = "exactCode")]
    pub exact_code: bool,
    // 仅班福联查传入。0 表示任意非零首位数。
    pub leading: Option<u8>,
    pub codes: Vec<String>,
    #[serde(alias = "exactAux")]
    pub exact_aux: bool,
    #[serde(alias = "missingDim", alias = "unassigned")]
    pub missing_dim: String,
    #[serde(alias = "auxKeys")]
    pub aux_keys: Vec<String>,
    #[serde(alias = "auxPeriodKeys")]
    pub aux_period_keys: Vec<(i64, String)>,
    #[serde(alias = "businessOnly")]
    pub business_only: bool,
    #[serde(alias = "redOnly")]
    pub red_only: bool,
    #[serde(alias = "amountMode")]
    pub amount_mode: String,
    #[serde(alias = "amountTol", deserialize_with = "amount_text")]
    pub amount_tol: String,
    #[serde(alias = "sortKeys")]
    pub sort_keys: Vec<(String, bool)>,
    #[serde(alias = "dimKeys")]
    pub dim_keys: Vec<String>,
    #[serde(alias = "dimFilters")]
    pub dim_filters: Vec<(String, String)>,
    #[serde(alias = "crossDim")]
    pub cross_dim: String,
    pub page: String,
    // 查账界面明确传原表、推算或辅助汇总。旧调用不传时保留跨期合并和分户联查。
    #[serde(alias = "balanceMode")]
    pub balance_mode: String,
    #[serde(alias = "balanceRangeKey")]
    pub balance_range_key: String,
    #[serde(alias = "runningBalance")]
    pub running_balance: Option<bool>,
    #[serde(alias = "auxSource")]
    pub aux_source: String,
    #[serde(alias = "rawPeriod")]
    pub raw_period: String,
    #[serde(alias = "auditItem")]
    pub audit_item: String,
    #[serde(alias = "auditStatus")]
    pub audit_status: String,
    #[serde(alias = "adjustments")]
    pub adjustments_raw: Option<Vec<String>>,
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
    pub excludes: Vec<String>,
    #[serde(alias = "includeWhole")]
    pub include_whole: bool,
    pub side: String,
    #[serde(deserialize_with = "amount_text")]
    pub low: String,
    #[serde(deserialize_with = "amount_text")]
    pub high: String,
    pub voucher: String,
    pub direct: bool,
    pub full: bool,
    #[serde(alias = "levelMode")]
    pub level_mode: String,
    pub level: usize,
    pub expand: Vec<String>,
    pub zero: bool,
    pub idle: bool,
    #[serde(alias = "hideAllZero")]
    pub hide_all_zero: bool,
    pub sort: Vec<(usize, bool)>,
}
impl Query {
    pub(crate) fn matches_member(&self, period: i64, ds: &str) -> bool {
        if self.aux_period_keys.is_empty() {
            self.matches_aux(ds)
        } else {
            self.aux_period_keys
                .iter()
                .any(|(p, k)| (*p == period || *p == period / 100) && k == ds)
        }
    }
    pub(crate) fn matches_aux(&self, ds: &str) -> bool {
        if !self.missing_dim.is_empty() {
            return if matches!(self.missing_dim.as_str(), "*" | "原始组合") {
                ds.is_empty()
            } else {
                !balance::dimensions(ds).any(|s| {
                    s.split_once(':')
                        .is_some_and(|(k, _)| k == self.missing_dim)
                })
            };
        }
        if !self.aux_keys.is_empty() {
            return self.aux_keys.iter().any(|k| k == ds);
        }
        if self.aux.is_empty() {
            return true;
        }
        if self.exact_aux {
            ds == self.aux
        } else if self.page == "月间" {
            let text = dims::decode(ds);
            self.aux.split([',', '，']).any(|s| text.contains(s))
        } else {
            let text = dims::decode(ds);
            self.aux.split_whitespace().all(|s| text.contains(s))
        }
    }
    pub(crate) fn matches_dims(&self, ds: &str) -> bool {
        self.dim_filters.iter().all(|(key, value)| {
            balance::dimensions(ds).any(|part| {
                part.split_once(':').is_some_and(|(k, v)| {
                    (k == key || key == "@party" && crate::importer::parse::party_kind(k))
                        && !v.is_empty()
                        && (value.is_empty() || dims::decode(v) == value.as_str())
                })
            })
        })
    }
}
fn amount_text<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    match Value::deserialize(d)? {
        Value::String(s) => Ok(s),
        Value::Number(n) => Ok(n.to_string()),
        Value::Null => Ok(String::new()),
        _ => Err(serde::de::Error::custom("金额格式无效")),
    }
}
pub fn clean_dims_display(s: &str) -> String {
    dims::parts(s)
        .map(|v| {
            v.strip_prefix("原文未拆分:")
                .or_else(|| v.strip_prefix("未拆分:"))
                .unwrap_or(v)
        })
        .map(dims::decode)
        .collect::<Vec<_>>()
        .join("；")
}
// 每期优先余额表，名称从该期起生效，直到同编码出现下一期记录。
fn account_history(table: &str) -> String {
    let conflict = balance::NAME_CONFLICT;
    format!(
        "SELECT code,p,
                CASE WHEN coalesce(min(b),min(j),min(name))=coalesce(max(b),max(j),max(name))
                     THEN coalesce(min(b),min(j),min(name)) ELSE '{conflict}' END name,
                lead(p) OVER (PARTITION BY code ORDER BY p) next_p
         FROM (SELECT code,p,name,CASE WHEN k='B' THEN name END b,CASE WHEN k='J' THEN name END j
               FROM {table} WHERE code<>'' AND trim(name)<>''
                 AND (k NOT IN ('B','H') OR cover != -1))
         GROUP BY code,p"
    )
}

pub(crate) fn account_names(c: &Connection, preview: bool) -> Result<Value> {
    let history = account_history(if preview { "stage" } else { "entries" });
    Ok(json!(sets(
        c,
        &format!("SELECT code,name FROM ({history}) WHERE next_p IS NULL")
    )?))
}

// 按编码和期间去重，跨年查询中每笔分录只匹配当时有效的上级名称。
pub(crate) fn account_search(alias: &str, expr: &str, term: &str) -> String {
    let word = quote(term);
    let history = account_history("entries");
    format!(
        "(instr({expr},{word})>0 OR ({alias}.code,{alias}.p) IN (
        SELECT j.code,j.p FROM ({history}) b
        JOIN (SELECT DISTINCT code,p FROM entries WHERE k IN ('J','A')) j ON {}
        WHERE instr(b.name,{word})>0 AND j.p>=b.p AND (b.next_p IS NULL OR j.p<b.next_p)))",
        balance::CHILD_SQL
    )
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
        "余额表借方",
        "余额表贷方",
        "序时账借方",
        "序时账贷方",
        "借方差额",
        "贷方差额",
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
#[derive(Default, Clone, Copy, PartialEq)]
pub enum TableKind {
    #[default]
    Other,
    Balance,
    AuxBalance,
}
#[derive(Default)]
pub struct Table {
    pub dim_keys: Vec<String>,
    pub kind: TableKind,
    pub col_keys: Vec<String>,
    pub meta: Value,
    pub row_ids: Vec<String>,
    pub row_meta: HashMap<String, Value>,
    pub summaries: std::collections::BTreeSet<String>,
    pub aux_members: HashMap<(String, String), std::collections::BTreeSet<(i64, String)>>,
    pub(super) aux_transfers: HashMap<(String, String), std::collections::BTreeSet<(i64, String)>>,
    pub(super) running_starts: HashMap<(String, String), Vec<(i64, Option<i64>)>>,
    pub incomplete_flows: HashSet<(String, String)>,
    pub(super) balance_sides: HashMap<(String, String), [Option<[i64; 2]>; 2]>,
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
    pub fn keys(&self) -> &[String] {
        if self.col_keys.is_empty() {
            &self.cols
        } else {
            &self.col_keys
        }
    }
    fn order(&self, q: &Query) -> Vec<(usize, bool)> {
        if q.sort_keys.is_empty() {
            return q.sort.clone();
        }
        q.sort_keys
            .iter()
            .filter_map(|(k, d)| self.keys().iter().position(|x| x == k).map(|i| (i, *d)))
            .collect()
    }
    pub fn page(&self, c: &Connection, start: usize) -> Result<Value> {
        let mut out = Vec::new();
        for (i, cells) in self.read_rows(c, start, 512, true)?.into_iter().enumerate() {
            let field = |key: &str| {
                self.keys()
                    .iter()
                    .position(|k| k == key)
                    .and_then(|j| cells.get(j))
                    .map(String::as_str)
                    .unwrap_or("")
            };
            let (kind, id) = if self.lines {
                ("entry", self.ids[start + i].0.to_string())
            } else if self.keys().iter().any(|k| k == "markSource") {
                ("voucher", field("voucherKey").to_owned())
            } else if self.keys().iter().any(|x| x == "opening") {
                (
                    "balance",
                    self.row_ids
                        .get(start + i)
                        .cloned()
                        .unwrap_or_else(|| json!([field("code"), field("dims")]).to_string()),
                )
            } else {
                (
                    "issue",
                    self.row_ids
                        .get(start + i)
                        .cloned()
                        .unwrap_or_else(|| json!(cells).to_string()),
                )
            };
            let mut row = json!({"rowKind":kind,"rowId":id,"cells":cells});
            if kind == "balance" && id.contains('\u{e000}') {
                row["auxiliary"] = serde_json::from_str::<Value>(&id)?[1].clone();
            }
            if let Some(extra) = self.row_meta.get(&id) {
                row.as_object_mut()
                    .unwrap()
                    .extend(extra.as_object().unwrap().clone());
            }
            if self.lines || kind == "voucher" {
                let (key, mark) = if self.lines {
                    let link = &cells[self.cols.len()..];
                    let key = link[0].clone();
                    row["voucherKey"] = json!(link[1]);
                    row["sourceId"] = json!(link[2]);
                    row["auxiliary"] = json!(link[3]);
                    row["cells"]
                        .as_array_mut()
                        .unwrap()
                        .truncate(self.cols.len());
                    (key, "分录")
                } else {
                    (id, "凭证")
                };
                row["markKey"] = json!(key);
                let mut st =
                    c.prepare_cached("SELECT tag,note FROM marks WHERE kind=? AND key=?")?;
                if let Some(r) = st.query([mark, &key])?.next()? {
                    row["tag"] = json!(r.get::<_, String>(0)?);
                    row["note"] = json!(r.get::<_, String>(1)?);
                };
            }
            out.push(row);
        }
        Ok(json!({"rows":out,"colKeys":self.keys()}))
    }
    pub fn info(&self) -> Value {
        let mut v = json!({"colKeys":self.keys(),"count":self.len(),"cols":self.cols,"debit":self.dr as f64/10000.,"credit":self.cr as f64/10000.,"open":self.opening.map(|v|v as f64/10000.),"note":self.note,"lines":self.lines});
        if let Some(meta) = self.meta.as_object() {
            v.as_object_mut().unwrap().extend(meta.clone());
        }
        v
    }
    pub fn sort(&mut self, q: &Query) {
        for &(i, desc) in self.order(q).iter().rev() {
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
        self.read_rows(c, start, limit, false)
    }
    fn read_rows(
        &self,
        c: &Connection,
        start: usize,
        limit: usize,
        metadata: bool,
    ) -> Result<Vec<Vec<String>>> {
        ensure!(limit <= 8192 && start <= self.len(), "读取范围无效");
        let end = (start + limit).min(self.len());
        if self.pairs.is_some() {
            let mut rows=sets(c,&format!("SELECT * FROM export_pairs WHERE rowid>{start} AND rowid<={end} ORDER BY rowid"))?;
            for r in &mut rows {
                r[7] = dims::decode(&r[7]).into_owned();
                for x in &mut r[10..13] {
                    *x = money(x.parse()?)
                }
            }
            return Ok(rows);
        }
        if !self.lines {
            return Ok(self.rows[start..end].to_vec());
        }
        let org = if self.col_keys.iter().any(|k| k == "org") {
            Some([super::setting(c, "单位")?, super::setting(c, "账簿")?])
        } else {
            None
        };
        let ids = &self.ids[start..end];
        let original_aux = matches!(self.meta["auxSource"].as_str(), Some("主账" | "辅助账"));
        let dimension = if original_aux {
            "e.dims".to_owned()
        } else {
            super::audit::effective("e")
        };
        let mut st=c.prepare_cached(&format!("SELECT e.day,e.word,e.no,e.code,e.name,e.memo,{},e.dr,e.cr,e.p,e.main,e.party,e.qty,e.unit,e.price,e.fx,s.file,s.sheet,e.line,e.id,e.v,e.src,e.extra,e.link,
 EXISTS(SELECT 1 FROM marks WHERE kind='分录' AND key=CAST(coalesce(e.link,e.id) AS TEXT)),EXISTS(SELECT 1 FROM marks WHERE kind='凭证' AND key=e.v),e.rawp,coalesce(e.top_code,''),coalesce(e.top_name,''),e.k FROM entries e JOIN sources s ON s.id=e.src WHERE e.id=?",dimension))?;
        let mut out = Vec::with_capacity(ids.len());
        for (id, run) in ids {
            let row = st.query_row([id], |r| {
                let t = |i: usize| r.get::<_, String>(i);
                let n = |i: usize| r.get::<_, i64>(i);
                let amount = |i: usize| {
                    r.get::<_, Option<i64>>(i)
                        .map(|a| a.map(money).unwrap_or_default())
                };
                let raw = t(6)?;
                let mut dims = clean_dims_display(&raw);
                let extra = t(22)?;
                if !original_aux
                    && !extra.is_empty()
                    && extra != raw
                    && !raw.ends_with(&format!("；{extra}"))
                {
                    let from = if r.get::<_, Option<i64>>(23)?.is_some() {
                        "主账"
                    } else {
                        "辅助账"
                    };
                    dims.push_str(&format!(
                        " 【辅助信息不一致，{from} {}】",
                        dims::decode(&extra)
                    ))
                }
                let word = t(1)?;
                let p = n(9)?;
                let mut note = Vec::new();
                if self.meta["auxSource"].is_string() {
                    note.push(if t(29)? == "A" {
                        "独立辅助账"
                    } else {
                        "主账"
                    });
                }
                if p % 100 > 12 {
                    note.push("含调整期数据");
                }
                let unnumbered = t(2)?.is_empty();
                if unnumbered {
                    note.push("原表无凭证号");
                }
                if r.get::<_, Option<i64>>(7)?.is_none() && r.get::<_, Option<i64>>(8)?.is_none() {
                    note.push("借贷金额空白，未计入合计");
                }
                let mut values = vec![
                    t(0)?,
                    if word.is_empty() || unnumbered {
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
                    dims::decode(&t(10)?).into_owned(),
                    dims::decode(&t(11)?).into_owned(),
                    t(12)?,
                    t(13)?,
                    t(14)?,
                    t(15)?,
                    t(16)?,
                    t(17)?,
                    n(18)?.to_string(),
                    if n(24)? != 0 { "☑" } else { "☐" }.into(),
                    if n(25)? != 0 { "☑" } else { "☐" }.into(),
                    note.join("，"),
                ];
                if let Some(org) = &org {
                    values.extend_from_slice(org);
                }
                for key in &self.dim_keys {
                    if matches!(key.as_str(), "一级编码" | "一级科目") {
                        values.push(t(if key == "一级编码" { 27 } else { 28 })?);
                        continue;
                    }
                    let value = dims::parts(&raw)
                        .filter_map(|x| x.split_once(':'))
                        .find(|(k, _)| k == key)
                        .map_or("", |(_, v)| v);
                    values.push(dims::decode(value).into_owned());
                }
                // 保持旧前端的行尾定位信息，结构化分页将其拆成独立字段。
                values.extend([
                    r.get::<_, Option<i64>>(23)?.unwrap_or(*id).to_string(),
                    if unnumbered { String::new() } else { t(20)? },
                    n(21)?.to_string(),
                ]);
                if metadata {
                    values.push(raw);
                }
                Ok(values)
            })?;
            out.push(row);
        }
        Ok(out)
    }
}
pub fn candidates(c: &Connection, no: &str, key: &str, step: i64) -> Result<Vec<Vec<String>>> {
    let mut sql = "SELECT v,rawp,word,no,day FROM entries WHERE k='J' AND no<>''".to_owned();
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
// 每个账套共用一份轻量目录，只保存分录号、凭证序号和科目、客商的内部编号。
#[derive(Default)]
struct NavPart {
    codes: HashMap<String, usize>,
    parties: HashMap<String, usize>,
    rows: Vec<(i64, usize, usize, usize)>,
    count: usize,
}
impl NavPart {
    fn read(c: &Connection, years: &[i64]) -> Result<Self> {
        fn intern(map: &mut HashMap<String, usize>, value: &str) -> usize {
            if let Some(&id) = map.get(value) {
                return id;
            }
            let id = map.len();
            map.insert(value.to_owned(), id);
            id
        }
        let mut part = Self::default();
        let mut st=c.prepare("SELECT id,v,code,party FROM entries WHERE k='J' AND p BETWEEN ? AND ? AND v<>'' AND no<>'' ORDER BY p,rawp,word,no,v,id")?;
        let mut prev = String::new();
        for year in years {
            let mut rs = st.query([year * 100, year * 100 + 99])?;
            while let Some(r) = rs.next()? {
                let key = r.get_ref(1)?.as_str()?;
                if key != prev {
                    part.count += 1;
                    prev.clear();
                    prev.push_str(key);
                }
                let code = intern(&mut part.codes, r.get_ref(2)?.as_str().unwrap_or(""));
                let party = intern(
                    &mut part.parties,
                    &dims::decode(r.get_ref(3)?.as_str().unwrap_or("")),
                );
                part.rows.push((r.get(0)?, part.count - 1, code, party));
            }
        }
        Ok(part)
    }
}
#[derive(Default)]
pub struct VoucherIndex {
    parts: Vec<NavPart>,
    by_id: Vec<(i64, usize)>,
    count: usize,
}
impl VoucherIndex {
    pub fn load(c: &Connection) -> Result<Self> {
        let years = c
            .prepare("SELECT DISTINCT p/100 FROM entries WHERE k='J' ORDER BY 1")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<i64>>>()?;
        let mut parts =
            match super::resources::parallel_read(c, &years, |db, ys| NavPart::read(db, ys))? {
                Some(parts) => parts,
                None => vec![NavPart::read(c, &years)?],
            };
        let mut by_id = Vec::with_capacity(parts.iter().map(|p| p.rows.len()).sum());
        let mut count = 0;
        for part in &mut parts {
            for (id, v, _, _) in &mut part.rows {
                *v += count;
                by_id.push((*id, *v));
            }
            count += part.count;
        }
        if !by_id.is_sorted() {
            by_id.sort_unstable();
        }
        Ok(Self {
            parts,
            by_id,
            count,
        })
    }
    fn voucher(&self, id: i64) -> Option<usize> {
        if let Some(&(key, v)) = self.by_id.get(id.wrapping_sub(1) as usize) {
            if key == id {
                return Some(v);
            }
        }
        self.by_id
            .binary_search_by_key(&id, |r| r.0)
            .ok()
            .map(|i| self.by_id[i].1)
    }
}
#[derive(Default)]
pub struct VoucherNav {
    scope: (String, String),
    hits: Vec<(usize, i64, usize)>,
}
impl VoucherNav {
    pub fn navigate(
        &mut self,
        c: &Connection,
        dir: &VoucherIndex,
        t: &Table,
        a: &Value,
        at: bool,
    ) -> Result<Value> {
        let scope = a["scope"].as_str().unwrap_or("filter");
        let source = a["source"]
            .as_i64()
            .or_else(|| a["source"].as_str()?.parse().ok());
        let key = a["key"]
            .as_str()
            .or_else(|| a["voucherKey"].as_str())
            .unwrap_or("");
        let field = match scope {
            "account" => "code",
            "party" => "party",
            "all" | "filter" => "",
            _ => anyhow::bail!("翻页范围无效"),
        };
        let value = if field.is_empty() {
            String::new()
        } else if let Some(v) = a[field].as_str() {
            v.to_owned()
        } else {
            c.query_row(
                &format!(
                    "SELECT {} FROM entries WHERE id=?",
                    if field == "party" {
                        dims::sql_text(field)
                    } else {
                        field.to_owned()
                    }
                ),
                [source],
                |r| r.get::<_, String>(0),
            )?
        };
        ensure!(field.is_empty() || !value.is_empty(), "来源缺少科目或客商");
        if self.scope.0 != scope || self.scope.1 != value {
            let mut hits = Vec::<(usize, i64, usize)>::new();
            if scope == "filter" {
                // 排序后同一凭证的分录可能不相邻，以首次命中的位置为准。
                let mut seen = vec![usize::MAX; dir.count];
                let mut link = c.prepare_cached("SELECT link FROM entries WHERE id=?")?;
                for &(id, _) in &t.ids {
                    let (v, src) = if let Some(v) = dir.voucher(id) {
                        (v, id)
                    } else {
                        let Some(src) = link.query_row([id], |r| r.get::<_, Option<i64>>(0))?
                        else {
                            continue;
                        };
                        let Some(v) = dir.voucher(src) else { continue };
                        (v, src)
                    };
                    if seen[v] == usize::MAX {
                        seen[v] = hits.len();
                        hits.push((v, src, 1));
                    } else {
                        hits[seen[v]].2 += 1;
                    }
                }
            } else {
                for part in &dir.parts {
                    let code = part.codes.get(&value).copied();
                    let party = part.parties.get(&value).copied();
                    for &(id, v, k, p) in &part.rows {
                        if scope == "account" && Some(k) != code
                            || scope == "party" && Some(p) != party
                        {
                            continue;
                        }
                        if let Some(last) = hits.last_mut().filter(|r| r.0 == v) {
                            last.2 += 1;
                        } else {
                            hits.push((v, id, 1));
                        }
                    }
                }
            }
            self.hits = hits;
            self.scope = (scope.into(), value);
        }
        let index = if at {
            a["index"].as_u64().map(|i| i as usize)
        } else {
            let first = c.query_row(
                "SELECT id FROM entries WHERE v=? AND k='J' LIMIT 1",
                [key],
                |r| r.get(0),
            )?;
            dir.voucher(first)
                .and_then(|v| self.hits.iter().position(|r| r.0 == v))
        }
        .ok_or_else(|| anyhow::anyhow!("凭证不在翻页范围"))?;
        ensure!(index < self.hits.len(), "凭证序号越界");
        let mut stmt = c.prepare_cached("SELECT v,line FROM entries WHERE id=?")?;
        let mut hit = |i: usize| -> Result<Value> {
            let Some(&(v, mut id, count)) = self.hits.get(i) else {
                return Ok(Value::Null);
            };
            if i == index && !at {
                if let Some(src) = source.filter(|&n| dir.voucher(n) == Some(v)) {
                    id = src;
                }
            }
            let (key, line) = stmt.query_row([id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?))
            })?;
            let matches: Vec<_> = if scope == "filter" && i == index && count > 1 {
                t.ids
                    .iter()
                    .filter(|(id, _)| dir.voucher(*id) == Some(v))
                    .map(|(id, _)| id.to_string())
                    .collect()
            } else {
                Vec::new()
            };
            Ok(json!({"v":key,"source":id.to_string(),"line":line,"count":count,"matches":matches}))
        };
        Ok(
            json!({"index":index,"total":self.hits.len(),"current":hit(index)?,"prev":hit(index.wrapping_sub(1))?,"next":hit(index+1)?}),
        )
    }
}
pub fn audit_page(c: &Connection, a: &Value) -> Result<Value> {
    let q = Query {
        page: "体检".into(),
        audit_item: a["auditItem"].as_str().unwrap_or("").into(),
        audit_status: a["auditStatus"].as_str().unwrap_or("").into(),
        ..Default::default()
    };
    let limit = a["limit"].as_i64().unwrap_or(100);
    let offset = a["offset"].as_i64().unwrap_or(0);
    ensure!(
        !q.audit_item.is_empty() && (1..=500).contains(&limit) && offset >= 0,
        "请指定检查项目和有效分页范围"
    );
    let mut t = query_inner(c, &q, &format!(" LIMIT {} OFFSET {offset}", limit + 1))?;
    let more = t.len() > limit as usize;
    t.rows.truncate(limit as usize);
    let mut page = t.page(c, 0)?;
    page["hasMore"] = json!(more);
    page["offset"] = json!(offset);
    Ok(page)
}
pub fn query(c: &Connection, q: &Query) -> Result<Table> {
    query_inner(c, q, "")
}
// 仅在十二月存在多张有效原表时，按体检口径补足各自未含的调整再比较。
fn december_conflict(c: &Connection, q: &Query, dec: i64) -> Result<bool> {
    let mut stmt = c.prepare(&format!("WITH originals AS (
        SELECT code,closing,cover,included FROM entries WHERE k='B' AND cover>=0 AND p=?1
        AND closing IS NOT NULL AND {})
        SELECT * FROM originals WHERE code IN (SELECT code FROM originals GROUP BY code HAVING count(*)>1)
        ORDER BY code",balance::code_filter(q)))?;
    let mut rows = stmt.query([dec])?;
    let mut adjustments = c.prepare_cached(
        "SELECT p,rawp,dr,cr FROM entries h
        WHERE code=?1 AND p BETWEEN ?2+1 AND ?2+87 AND (k='J' OR (k='B' AND firstp=p AND cover>=0
        AND coalesce(dr,cr) IS NOT NULL AND NOT EXISTS(SELECT 1 FROM entries j
        WHERE j.k='J' AND j.code=h.code AND j.rawp=h.rawp)))",
    )?;
    let mut flows = super::audit::Adjustments::new();
    let mut previous = None;
    let mut last = None;
    while let Some(row) = rows.next()? {
        let code: String = row.get(0)?;
        if last.as_ref() != Some(&code) {
            flows.clear();
            previous = None;
            let mut adj = adjustments.query(params![code, dec])?;
            while let Some(r) = adj.next()? {
                let (d, t): (Option<i64>, Option<i64>) = (r.get(2)?, r.get(3)?);
                let net = flows.entry((r.get(0)?, r.get(1)?)).or_insert(Some(0));
                *net = net
                    .zip(d.or(t))
                    .map(|(n, _)| n + i128::from(d.unwrap_or(0)) - i128::from(t.unwrap_or(0)));
            }
            last = Some(code);
        }
        let cover = row.get(2)?;
        let included: Vec<String> = serde_json::from_str(row.get_ref(3)?.as_str()?)?;
        if cover == 0 && included.is_empty() && !flows.is_empty() {
            return Ok(true);
        }
        let value =
            super::audit::adjusted_closing(row.get(1)?, cover, &included, &flows, &mut vec![])?;
        if value.is_none() || previous.is_some() && previous != value {
            return Ok(true);
        }
        previous = value;
    }
    Ok(false)
}

fn query_inner(c: &Connection, q: &Query, audit_limit: &str) -> Result<Table> {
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
    let raw_rule = rules.len();
    if !q.raw_period.is_empty() {
        let field = if q.page == "体检" {
            "coalesce(raw_period,rawp)"
        } else {
            "rawp"
        };
        rules.push(format!("{field}={}", quote(&q.raw_period)))
    }
    if let Some(adjustments) = &q.adjustments_raw {
        rules.push(format!(
            "(p%100<=12 OR rawp IN ({}))",
            adjustments
                .iter()
                .map(|x| quote(x))
                .collect::<Vec<_>>()
                .join(",")
        ));
    }
    if q.page == "体检" {
        if !q.audit_item.is_empty() {
            rules.push(format!("item={}", quote(&q.audit_item)))
        }
        if !matches!(q.audit_status.as_str(), "" | "待处理" | "已核实") {
            rules.push(format!("status={}", quote(&q.audit_status)))
        }
    }
    ensure!(
        q.from == 0 || q.to == 0 || q.from <= q.to,
        "起始月份不能晚于截止月份"
    );
    if q.page == "体检" {
        let reviews = super::audit::Reviews::read(c, &q.audit_item)?;
        let mut suspended = String::new();
        if matches!(q.audit_status.as_str(), "待处理" | "已核实") {
            let negate = if q.audit_status == "待处理" {
                "NOT"
            } else {
                ""
            };
            rules.push(format!(
                "status IN ('有差异','待核实') AND {negate} ({})",
                reviews.filter("group_key")
            ));
            suspended = format!("WHERE {negate} ({})", reviews.filter("('挂起:'||rowid)"));
        }
        let period = rules.join(" AND ");
        let mut t = Table::small(
            "原始期间|检查项目|结果与差异|科目编码|凭证标识|源表号|行号|来源文件|工作表|余额表借方|余额表贷方|序时账借方|序时账贷方|借方差额|贷方差额",
        );
        t.col_keys = "rawp|item|result|code|voucherKey|src|line|file|sheet|refDr|refCr|bookDr|bookCr|drDelta|crDelta"
            .split('|')
            .map(String::from)
            .collect();
        t.rows=sets(c,&format!("SELECT coalesce(raw_period,rawp),item,result,code,v,src,line,s.file,s.sheet,json_patch(json_remove(coalesce(evidence,'{{}}'),'$.members'),json_object('memberCount',coalesce(json_extract(evidence,'$.memberCount'),json_array_length(evidence,'$.members')),'issueId',issues.rowid,'status',status,'groupKey',group_key,'rowCount',row_count,'rawPeriod',coalesce(raw_period,rawp),'drDelta',dr_delta,'crDelta',cr_delta)),p FROM issues LEFT JOIN sources s ON s.id=src WHERE {} ORDER BY status IN ('待核实','有差异') DESC,p,item,issues.rowid{audit_limit}",if period.is_empty(){"1"}else{&period}))?;
        let sources = sets(c, "SELECT id,file,sheet FROM sources")?
            .into_iter()
            .map(|r| (r[0].clone(), r))
            .collect::<HashMap<_, _>>();
        for row in &mut t.rows {
            let p = row.pop().unwrap().parse::<i64>()?;
            let evidence = row.pop().unwrap();
            if evidence.is_empty() {
                continue;
            }
            let mut data: Value = serde_json::from_str(&evidence)?;
            if row[1].starts_with("辅助") {
                row[2] = dims::decode(&row[2]).into_owned();
                for k in ["object", "prior", "current"] {
                    if let Some(s) = data[k].as_str().filter(|s| s.contains('\u{e000}')) {
                        let text = json!(dims::decode(s));
                        data[format!("{k}Raw")] = data[k].clone();
                        data[k] = text;
                    }
                }
            }
            let labels = match row[1].as_str() {
                "账表发生核对" => ["序时账", "科目余额表"],
                "科目余额变动" => ["期初加借减贷", "原表期末"],
                "辅助余额核对" | "辅助余额同维度多行" => {
                    ["科目余额表", "辅助余额表"]
                }
                "跨年衔接" | "辅助跨年衔接" => ["上年期末含调整", "本年期初"],
                "辅助分配" => ["主账", "辅助明细"],
                _ => ["借方", "贷方"],
            };
            for (prefix, label) in ["book", "ref"].iter().zip(labels) {
                let field = |k: &str, i: usize| {
                    data.get(format!("{prefix}{k}"))
                        .cloned()
                        .unwrap_or_else(|| json!(row[i].parse::<i64>().ok()))
                };
                let src = field("Src", 5);
                let line = field("Line", 6);
                let mut ids = data
                    .get(format!("{prefix}Ids"))
                    .or_else(|| data.get("sources"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .split(',')
                    .filter_map(|x| x.parse::<i64>().ok())
                    .collect::<std::collections::BTreeSet<_>>();
                ids.extend(src.as_i64());
                let list = ids
                    .into_iter()
                    .map(|id| {
                        let file = sources.get(&id.to_string());
                        json!({"src":id,"file":file.map(|r|&r[1]),"sheet":file.map(|r|&r[2])})
                    })
                    .collect::<Vec<_>>();
                data[format!("{prefix}Sources")] = Value::Array(list);
                let file = sources.get(&src.to_string());
                data[format!("{prefix}Source")] = json!({"label":label,"src":src,"line":line,"file":file.map(|r|&r[1]),"sheet":file.map(|r|&r[2])});
            }
            data["from"] = json!(data["from"].as_i64().filter(|&n| n > 0).unwrap_or(p));
            data["to"] = json!(p);
            let mut adj = data["adj"]
                .as_str()
                .unwrap_or("")
                .split(',')
                .filter(|x| !x.is_empty())
                .collect::<std::collections::BTreeSet<_>>();
            if p % 100 > 12 {
                adj.insert(&row[0]);
            }
            data["adjustments"] = json!(adj);
            if labels[0] == "借方" {
                data["bookDr"] = data["bookAmount"].clone();
                data["refCr"] = data["refAmount"].clone();
            }
            for k in [
                "bookAmount",
                "refAmount",
                "bookOpening",
                "refOpening",
                "bookDr",
                "bookCr",
                "refDr",
                "refCr",
                "drDelta",
                "crDelta",
                "delta",
            ] {
                if let Some(n) = data[k].as_i64() {
                    data[k] = json!(money(n));
                }
            }
            for key in ["refDr", "refCr", "bookDr", "bookCr", "drDelta", "crDelta"] {
                row.push(if row[1] == "账表发生核对" {
                    data[key].as_str().unwrap_or_default().into()
                } else {
                    String::new()
                })
            }
            let id = format!("体检:{}", data["issueId"]);
            row.push(id.clone());
            t.row_meta.insert(id, data);
        }
        if period.is_empty() && balance::enabled(c)? && super::audit::journal_only(c)? {
            let mut row = vec![String::new(); 15];
            row[1] = "余额来源".into();
            row[2] = format!("{}，未与原余额表核对", balance::SOURCE);
            row.push("余额来源".into());
            t.row_meta.insert(
                "余额来源".into(),
                json!({"status":"说明","groupKey":"余额来源","rowCount":0}),
            );
            t.rows.insert(0, row);
        }
        if period.is_empty()
            || (q.audit_item.is_empty() || q.audit_item == "挂起")
                && matches!(q.audit_status.as_str(), "" | "待核实" | "待处理" | "已核实")
                && q.raw_period.is_empty()
                && q.from == 0
                && q.to == 0
        {
            for mut r in sets(c,&format!("SELECT '',kind||CASE WHEN kind IN ('分录','凭证') THEN '勾选待核' ELSE '待核' END,reason||summary,'','','','','','',rowid FROM pending {suspended} ORDER BY rowid{audit_limit}"))?{
                let id=r.pop().unwrap();
                r.resize(15,String::new());
                r.push(format!("挂起:{id}"));
                t.row_meta.insert(format!("挂起:{id}"),json!({"issueId":format!("挂起:{id}"),"status":"待核实","groupKey":format!("挂起:{id}"),"rowCount":1}));
                t.rows.push(r);
            }
        }
        for data in t.row_meta.values_mut() {
            reviews.annotate(data);
        }
        t.rows.retain(|r| {
            r[..15].join(" ").contains(&q.search)
                && r[2].contains(&q.include)
                && (q.exclude.is_empty() || !r[2].contains(&q.exclude))
        });
        t.sort(q);
        // 仅以独立编号绑定证据。两张表同一行的六列金额也可能完全相同。
        t.row_ids = t.rows.iter_mut().map(|r| r.pop().unwrap()).collect();
        return Ok(t);
    }
    if q.page == "余额" || q.page == "辅助余额" {
        let mut t = balance::view(c, q)?;
        if q.page == "辅助余额" {
            // 界面用首个月份键确定双击的分户。汇总行把本户放在首位，保留原始凭证清单。
            for (id, meta) in &mut t.row_meta {
                // 跨年旧接口使用年度键。承接行另有公共维度，仍按原组合核实承接。
                if meta.get("auxiliary").is_some() {
                    continue;
                }
                let Some(keys) = meta.get_mut("auxPeriodKeys").and_then(Value::as_array_mut) else {
                    continue;
                };
                let Some(p) = keys.first().and_then(|k| k[0].as_i64()) else {
                    continue;
                };
                if p < 10000 {
                    continue;
                }
                let (_, owner): (String, String) = serde_json::from_str(id)?;
                if !owner.is_empty() && keys[0][1] != owner {
                    if let Some(i) = keys.iter().position(|k| k[1] == owner) {
                        keys[..=i].rotate_right(1);
                    } else {
                        keys.insert(0, json!([p, owner]));
                    }
                }
            }
        }
        return Ok(t);
    }
    let is_aux = q.page == "辅助明细";
    let detail = is_aux || q.page == "明细";
    if q.from > 0 && q.from % 100 > 1 && q.raw_period.is_empty() {
        rules.push(format!("(p/100>{} OR length(rawp)<>4)", q.from / 100));
    }
    let (flows, dims) = if is_aux && !q.aux_source.is_empty() {
        let source = match q.aux_source.as_str() {
            "主账" => "k='J'",
            "辅助账" => "k='A'",
            _ => anyhow::bail!("辅助明细来源无效"),
        };
        (source.into(), "dims".into())
    } else if is_aux && !q.missing_dim.is_empty() {
        let (flows, _) = balance::aux_entries(c)?;
        (format!("({flows} OR (k='J' AND dims='' AND NOT EXISTS(SELECT 1 FROM entries a WHERE a.link=entries.id)))"),super::audit::effective("entries"))
    } else if is_aux {
        balance::aux_entries(c)?
    } else {
        ("k='J'".into(), "dims".into())
    };
    rules.push(flows);
    if q.page == "明细" && q.leading.is_some() && !q.codes.is_empty() {
        let members = q.codes.iter().map(|s| quote(s)).collect::<Vec<_>>().join(",");
        rules.push(format!("code IN ({members})"));
    } else if !q.code.is_empty() {
        rules.push(balance::code_filter(q));
    }
    // 主账原始月的滚算起点另取，不能让界面日期截断必需的前月凭证。
    let original_scope = rules
        .iter()
        .enumerate()
        .filter(|(i, _)| q.raw_period.is_empty() || *i > raw_rule || is_aux && *i < raw_rule)
        .map(|(_, s)| s.as_str())
        .collect::<Vec<_>>()
        .join(" AND ");
    if is_aux && q.business_only {
        rules.push(balance::BUSINESS_ONLY.into());
    }
    for (key, value) in &q.dim_filters {
        ensure!(
            !key.is_empty()
                && !matches!(key.as_str(), "未拆分" | "原文未拆分")
                && !key.contains(['；', ':', '\0'])
                && !value.contains('\0'),
            "辅助条件无效"
        );
        if key == "@party" {
            continue;
        }
        let end = if value.is_empty() { "" } else { "；" };
        let value = dims::encode(value);
        rules.push(format!(
            "instr('；'||({dims})||'；',{})>0",
            quote(&format!("；{key}:{value}{end}"))
        ));
    }
    if !q.missing_dim.is_empty() {
        ensure!(!q.missing_dim.contains(['；', ':', '\0']), "辅助条件无效");
        if matches!(q.missing_dim.as_str(), "*" | "原始组合") {
            rules.push(format!("({dims})=''"));
        } else {
            rules.push(format!(
                "instr('；'||({dims})||'；',{})=0",
                quote(&format!("；{}:", q.missing_dim))
            ));
        }
    } else if !q.aux_period_keys.is_empty() {
        let keys = q
            .aux_period_keys
            .iter()
            .map(|(year, key)| format!("({year},{})", quote(key)))
            .collect::<Vec<_>>()
            .join(",");
        rules.push(format!(
            "((p/100,({dims})) IN (VALUES {keys}) OR (p,({dims})) IN (VALUES {keys}))"
        ));
    } else if !q.aux_keys.is_empty() || q.exact_aux && !q.aux.is_empty() {
        let keys = if q.aux_keys.is_empty() {
            std::slice::from_ref(&q.aux)
        } else {
            &q.aux_keys
        };
        let keys = keys.iter().map(|key| quote(key)).collect::<Vec<_>>();
        rules.push(format!("({dims}) IN ({})", keys.join(",")));
    } else {
        for s in q.aux.split_whitespace() {
            rules.push(format!(
                "instr({},{})>0",
                dims::sql_text(&format!(
                    "({dims})||' '||CASE WHEN k='A' AND extra LIKE '冲突 %' THEN '' ELSE extra END"
                )),
                quote(s)
            ))
        }
    }
    let scope = rules.join(" AND ");
    let mut t=Table::small("记账日期|凭证字号|科目编码|科目名称|摘要|辅助项目|借方金额|贷方金额|方向|逐笔余额|原始期间|主维度|往来对象|数量|单位|单价|原币及汇率|来源文件|工作表|行号|分录|整张|说明");
    t.col_keys="day|no|code|name|memo|dims|dr|cr|dir|running|rawp|main|party|qty|unit|price|fx|file|sheet|line|entryMark|voucherMark|note".split('|').map(String::from).collect();
    if q.page == "分录清单" {
        t.col_keys.extend(["org".into(), "book".into()]);
        t.cols.extend(["核算单位".to_string(), "账簿".to_string()])
    }
    ensure!(
        q.dim_keys.len() + t.cols.len() <= 16384
            && q.dim_keys.iter().collect::<HashSet<_>>().len() == q.dim_keys.len(),
        "维度列过多或重复"
    );
    t.dim_keys = q.dim_keys.clone();
    t.cols.extend(q.dim_keys.iter().cloned());
    t.col_keys
        .extend(q.dim_keys.iter().map(|k| format!("dim:{k}")));
    t.lines = true;
    let mut running = HashMap::new();
    let calculate = detail && q.running_balance != Some(false);
    if calculate {
        let mut base = q.clone();
        base.search.clear();
        base.raw_period.clear();
        if is_aux {
            base.dim_filters.clear();
            base.missing_dim.clear();
            base.aux.clear();
            base.aux_keys.clear();
            base.aux_period_keys.clear();
        }
        base.level = usize::MAX;
        base.zero = false;
        base.idle = false;
        base.hide_all_zero = false;
        base.sort.clear();
        base.sort_keys.clear();
        // 原始月只滚本月。缺本月期初才回到同年最近的可靠起点，并核对中间凭证。
        let target = if !is_aux && !q.raw_period.is_empty() {
            c.query_row(
                "SELECT min(p) FROM entries WHERE k='J' AND rawp=? AND p%100 BETWEEN 1 AND 12",
                [&q.raw_period],
                |r| r.get::<_, Option<i64>>(0),
            )?
        } else {
            None
        };
        if let Some(p) = target {
            base.from = p;
            base.to = p;
        }
        let (from, to) = balance::bounds(c, &base)?;
        let has_balance = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM entries WHERE k=? LIMIT 1)",
            [if is_aux { "H" } else { "B" }],
            |r| r.get::<_, bool>(0),
        )?;
        if has_balance
            || (!is_aux || !q.aux.is_empty() && q.dim_filters.is_empty()) && balance::enabled(c)?
        {
            // 逐年重取期初，优先保留原账衔接差异，并应用损益清零和跨年滚存。
            for year in from / 100..=to / 100 {
                base.from = from.max(year * 100 + 1);
                base.to = to.min(year * 100 + 12);
                if !is_aux && has_balance && q.running_balance.is_none() {
                    let p = base.from;
                    let start=c.query_row(&format!("SELECT max(firstp) FROM (
                        SELECT firstp FROM entries WHERE k='B' AND cover>=0 AND opening IS NOT NULL
                        AND firstp BETWEEN ?1 AND ?2 AND p/100=?2/100 AND {scope}
                        UNION ALL SELECT json_extract(evidence,'$.from') FROM issues WHERE ?3 AND item='红冲归零'
                        AND p BETWEEN ?2 AND ?1+11 AND json_extract(evidence,'$.balanceZero')=1
                        AND json_extract(evidence,'$.from') BETWEEN ?1 AND ?2 AND {scope})", scope=balance::code_filter(q)),
                        params![year*100+1,p,target.is_some()],|r|r.get::<_,Option<i64>>(0))?;
                    if target.is_some() && start.is_none() {
                        t.note = "缺少可靠期初，逐笔余额留空".into();
                        continue;
                    }
                    let start = start.unwrap_or(year * 100 + 1);
                    // 同一时点的原表都能证明冲突，即使累计表起点早于滚算起点。
                    if c.query_row(&format!("WITH originals AS (
                        SELECT code,firstp,p,opening,closing FROM entries
                        WHERE k='B' AND cover>=0 AND p BETWEEN ?2/100*100+1 AND ?2/100*100+99 AND {})
                        SELECT EXISTS(SELECT 1 FROM originals WHERE p BETWEEN ?1-1 AND ?2 AND p%100<>12
                            GROUP BY code,p HAVING min(closing)<>max(closing))
                        OR EXISTS(SELECT 1 FROM originals WHERE firstp BETWEEN ?1 AND ?2
                            GROUP BY code,firstp HAVING min(opening)<>max(opening))",
                        balance::code_filter(q)), params![start,base.to], |r|r.get::<_,bool>(0))?
                        || base.to%100==12 && december_conflict(c,q,base.to)? {
                        t.note = "账表余额冲突待核，逐笔余额留空".into();
                        continue;
                    }
                    // 月份覆盖按整本序时账判断，科目当月无分录时仍须核对原表的零发生。
                    if target.is_some() && start<p && !c.query_row(&format!("WITH actual AS (
                        SELECT p,sum(ifnull(dr,0)) d,sum(ifnull(cr,0)) t FROM entries
                        WHERE {original_scope} AND p>=?1 AND p<?2 GROUP BY p),
                        prior AS (SELECT p,ifnull(d,0) d,ifnull(t,0) t FROM
                            (SELECT DISTINCT p FROM flows WHERE p>=?1 AND p<?2)
                            LEFT JOIN actual USING(p)),
                        anchor AS (SELECT min(opening) lo,max(opening) hi FROM entries
                            WHERE k='B' AND code=?3 AND firstp=?1 AND p/100=?2/100 AND cover>=0),
                        checks AS (SELECT b.id,b.dr,b.cr,b.opening,b.closing,sum(j.d) d,sum(j.t) t,
                            (SELECT lo FROM anchor)+coalesce((SELECT sum(d-t) FROM prior WHERE p<b.firstp),0) expected
                            FROM entries b JOIN prior j ON j.p BETWEEN b.firstp AND b.p
                            WHERE b.k='B' AND b.code=?3 AND b.cover>=0 AND b.firstp>=?1 AND b.p<?2
                            GROUP BY b.id)
                        SELECT count(*)=?2-?1 AND (SELECT lo IS hi FROM anchor) AND NOT EXISTS(SELECT 1 FROM checks
                            WHERE ((dr IS NOT NULL OR cr IS NOT NULL) AND (ifnull(dr,0)<>d OR ifnull(cr,0)<>t))
                                OR opening<>expected OR closing<>expected+d-t OR closing-opening<>d-t) FROM prior"),
                        params![start,p,q.code],|r|r.get::<_,bool>(0))? {
                        t.note="中间月份序时账缺失或账表不符待核，逐笔余额留空".into();
                        continue;
                    }
                    if target.is_some() {
                        base.from = start;
                    }
                } else if target.is_some() && q.running_balance.is_none() {
                    t.note = "缺少可靠期初，逐笔余额留空".into();
                    continue;
                }
                let balances = balance::build(c, &base, is_aux)?;
                if balances
                    .rows
                    .iter()
                    .any(|r| r[13].contains(balance::SOURCE))
                {
                    t.note = balance::SOURCE.into();
                }
                if is_aux {
                    // 沿用余额表已核实的月份和原始组合，避免交接前后同一标签串户。
                    let mut owners = HashMap::new();
                    let mut amounts = Vec::new();
                    for row in &balances.rows {
                        let key = (row[0].clone(), row[3].clone());
                        let Some(members) = balances.aux_members.get(&key) else {
                            continue;
                        };
                        // 成员键只限定凭证范围，覆盖全组也须核对本户或唯一承接关系。
                        let linked = !q.aux_keys.is_empty() || !q.aux_period_keys.is_empty();
                        let complete_group =
                            linked && members.iter().all(|(p, s)| q.matches_member(*p, s));
                        let own_account = if complete_group && q.aux.is_empty() {
                            // 仅传月份键的旧联查可取项目自己的原表，不能把客户原表下放给项目。
                            members.iter().all(|(_, raw)| {
                                dims::parts(raw).all(|v| dims::parts(&row[3]).any(|s| s == v))
                            })
                        } else if q.exact_aux && !q.aux.is_empty() {
                            q.aux == row[3] && (complete_group || q.matches_member(year, &row[3]))
                        } else {
                            q.matches_member(year, &row[3])
                        };
                        let exact_transfer = q.exact_aux
                            && !q.aux.is_empty()
                            && (!linked || complete_group)
                            && q.matches_dims(&q.aux)
                            && balances.aux_transfers.get(&key).is_some_and(|verified| {
                                verified.iter().any(|(_, s)| s == &q.aux)
                                    && members.iter().all(|m| m.1 != q.aux || verified.contains(m))
                            });
                        if !(own_account && q.matches_dims(&row[3]) || exact_transfer)
                            || (row[13].contains(balance::SOURCE)
                                && (q.aux.is_empty() || !q.dim_filters.is_empty() || has_balance))
                        {
                            continue;
                        }
                        let mut starts = balances
                            .running_starts
                            .get(&key)
                            .into_iter()
                            .flatten()
                            .peekable();
                        let mut value = crate::reports::signed(row, 4)?;
                        let mut segment = None;
                        for (p, raw) in members {
                            while let Some(&&(start, opening)) = starts.peek() {
                                if start > *p {
                                    break;
                                }
                                starts.next();
                                value = opening;
                                segment = None;
                            }
                            let Some(opening) = value else { continue };
                            let index = *segment.get_or_insert_with(|| {
                                amounts.push(opening);
                                amounts.len() - 1
                            });
                            owners
                                .entry((row[0].as_str(), *p, raw.as_str()))
                                .and_modify(|owner| *owner = None)
                                .or_insert(Some(index));
                        }
                    }
                    let mut chosen = HashSet::new();
                    let mut st=c.prepare(&format!("SELECT id,dr,cr,code,{dims},({scope}),p FROM entries WHERE {original_scope} AND p BETWEEN ? AND ? ORDER BY p,rawp,day,id"))?;
                    let mut rows = st.query([year * 100 + 1, year * 100 + 99])?;
                    while let Some(r) = rows.next()? {
                        let code = r.get_ref(3)?.as_str()?;
                        let raw = r.get_ref(4)?.as_str()?;
                        let p: i64 = r.get(6)?;
                        let Some(&Some(key)) = owners.get(&(code, p, raw)) else {
                            continue;
                        };
                        let v = &mut amounts[key];
                        if (base.from == from || !q.raw_period.is_empty())
                            && r.get::<_, Option<bool>>(5)?.unwrap_or(false)
                            && chosen.insert(key)
                        {
                            t.opening = if chosen.len() == 1 { Some(*v) } else { None };
                        }
                        let dr = r.get::<_, Option<i64>>(1)?.unwrap_or(0);
                        let cr = r.get::<_, Option<i64>>(2)?.unwrap_or(0);
                        *v = v
                            .checked_add(dr)
                            .and_then(|x| x.checked_sub(cr))
                            .ok_or_else(|| anyhow::anyhow!("余额超限"))?;
                        running.insert(r.get::<_, i64>(0)?, *v);
                    }
                    continue;
                }
                let mut begin = (!balances.rows.is_empty()).then_some(0i64);
                let mut starts = std::collections::BTreeMap::new();
                let parents = balance::parents(balances.rows.iter().map(|r| r[0].as_str()));
                for row in &balances.rows {
                    if !q.exact_code && parents.contains(row[0].as_str()) {
                        continue;
                    }
                    let val = crate::reports::signed(row, 4)?;
                    begin = begin.and_then(|b| b.checked_add(val?));
                    if let Some(values) = balances
                        .running_starts
                        .get(&(row[0].clone(), String::new()))
                    {
                        for &(p, value) in values {
                            let sum = starts.entry(p).or_insert(Some(0i64));
                            *sum = sum.and_then(|n| n.checked_add(value?));
                        }
                    }
                }
                if base.from == from && q.raw_period.is_empty() {
                    t.opening = begin;
                }
                let mut st = c.prepare(&format!(
                    "SELECT id,dr,cr,rawp,p FROM entries WHERE {original_scope} AND p BETWEEN ? AND ? ORDER BY p,rawp,day,id"
                ))?;
                let mut rows = st.query([base.from, target.unwrap_or(year * 100 + 99)])?;
                let mut starts = starts.into_iter().peekable();
                while let Some(r) = rows.next()? {
                    // 断点当期可能没有本科目分录，跳号调整也要应用此前的断点。
                    let p = r.get::<_, i64>(4)?;
                    while let Some((_, value)) = starts.next_if(|&(start, _)| start <= p) {
                        begin = value;
                    }
                    let Some(mut v) = begin else {
                        t.note = "缺少有效期初或中间月份分录，对应逐笔余额留空".into();
                        continue;
                    };
                    let visible =
                        q.raw_period.is_empty() || r.get_ref(3)?.as_str()? == q.raw_period;
                    if visible && !q.raw_period.is_empty() {
                        t.opening.get_or_insert(v);
                    }
                    let dr = r.get::<_, Option<i64>>(1)?.unwrap_or(0);
                    let cr = r.get::<_, Option<i64>>(2)?.unwrap_or(0);
                    v = v
                        .checked_add(dr)
                        .and_then(|x| x.checked_sub(cr))
                        .ok_or_else(|| anyhow::anyhow!("余额超限"))?;
                    begin = Some(v);
                    if visible {
                        running.insert(r.get::<_, i64>(0)?, v);
                    }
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
    for (col, s) in [("word||'-'||no", &q.number), ("memo", &q.include)] {
        if !s.is_empty() {
            rules.push(format!("instr({col},{})>0", quote(s)))
        }
    }
    if !q.search.is_empty() {
        rules.push(account_search("entries", "code||' '||name", &q.search));
    }
    for term in q
        .excludes
        .iter()
        .chain([&q.exclude])
        .filter(|s| !s.is_empty())
    {
        rules.push(format!("instr(memo,{})=0", quote(term)))
    }
    if q.side == "借" {
        rules.push("dr!=0".into())
    }
    if q.side == "贷" {
        rules.push("cr!=0".into())
    }
    use crate::importer::parse::amount;
    if q.red_only {
        rules.push("(dr<0 OR cr<0)".into());
    }
    let val = "coalesce(nullif(dr,0),cr,0)";
    let absolute = matches!(q.amount_mode.as_str(), "abs" | "signed_pair");
    let expr = if absolute {
        format!("abs({val})")
    } else {
        val.to_owned()
    };
    let tol = amount(&q.amount_tol)?.unwrap_or(0);
    ensure!(tol >= 0, "金额误差不能为负数");
    let low = amount(&q.low)?;
    let high = if matches!(q.amount_mode.as_str(), "exact" | "signed_pair") {
        low
    } else {
        amount(&q.high)?
    };
    for (op, v, delta) in [(">=", low, -tol), ("<=", high, tol)] {
        if let Some(n) = v {
            let n = if absolute {
                n.checked_abs().ok_or_else(|| anyhow::anyhow!("金额超限"))?
            } else {
                n
            };
            rules.push(format!("{expr}{op}{}", n.saturating_add(delta)));
        }
    }
    if q.page == "凭证" {
        rules = vec![format!("k='J' AND no<>'' AND v={}", quote(&q.voucher))]
    }
    if q.page == "分录清单" {
        let direct = "id IN (SELECT CAST(key AS INTEGER) FROM marks WHERE kind='分录')";
        rules.push(if q.include_whole {
            format!("({direct} OR v IN (SELECT key FROM marks WHERE kind='凭证'))")
        } else {
            direct.into()
        })
    }
    if q.page == "凭证清单" {
        rules.push("no<>''".into());
        let mut list = Table::small(
            "记账日期|凭证字号|原始期间|勾选来源|摘要|分录数|借方合计|贷方合计|凭证标识|单位|账簿",
        );
        list.col_keys = "day|no|rawp|markSource|memo|count|dr|cr|voucherKey|org|book"
            .split('|')
            .map(String::from)
            .collect();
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
    let sort = if q.sort_keys.is_empty() {
        q.sort
            .iter()
            .filter_map(|(i, d)| t.keys().get(*i).map(|key| (key.clone(), *d)))
            .collect()
    } else {
        q.sort_keys.clone()
    };
    let mut order = vec![];
    for (k, d) in &sort {
        if let Some(key) = k.strip_prefix("dim:") {
            let prefix = quote(&format!("；{key}:"));
            let tail =
                format!("substr('；'||dims||'；',instr('；'||dims,{prefix})+length({prefix}))");
            let value = dims::sql_text(&format!("substr({tail},1,instr({tail},'；')-1)"));
            order.push(format!(
                "CASE WHEN instr('；'||dims,{prefix})>0 THEN {value} END {}",
                if *d { "DESC" } else { "ASC" }
            ));
        } else {
            let direction = if *d { "DESC" } else { "ASC" };
            let expr = match k.as_str() {
                "day" | "code" | "name" | "memo" | "dims" | "dr" | "cr" | "main" | "party"
                | "unit" | "fx" | "line" => k,
                "no" => "word||no",
                "qty" => "CAST(qty AS REAL)",
                "price" => "CAST(price AS REAL)",
                "file" => "(SELECT file FROM sources WHERE id=entries.src)",
                "sheet" => "(SELECT sheet FROM sources WHERE id=entries.src)",
                "rawp" => {
                    order.push(format!("p {direction}"));
                    "rawp"
                }
                _ => continue,
            };
            order.push(format!("{expr} {direction}"));
        }
    }
    if detail && order.is_empty() {
        order.push("p,rawp,day".into())
    }
    order.push("id".into());
    if let Some(d) = q.leading {
        ensure!(d <= 9 && q.page == "明细", "请在科目明细中选择首位数");
    }
    let hint = if q.code.is_empty()
        && q.from == 0
        && q.to == 0
        && q.dim_filters.is_empty()
        && matches!(q.page.as_str(), "序时账" | "明细")
    {
        "NOT INDEXED"
    } else {
        ""
    };
    // 大范围序时账按行号分段，借贷金额和日期按原列排序，末键保持原行顺序。
    if hint != ""
        && !detail
        && !sort.is_empty()
        && sort
            .iter()
            .all(|(j, _)| matches!(j.as_str(), "day" | "dr" | "cr" | "rawp"))
        && (!sort.iter().any(|(j, _)| j == "rawp")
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
                for (j, desc) in &sort {
                    let ord = match j.as_str() {
                        "day" => a.4.cmp(&b.4),
                        "dr" => a.1.cmp(&b.1),
                        "cr" => a.2.cmp(&b.2),
                        _ => a.3.cmp(&b.3),
                    };
                    if !ord.is_eq() {
                        return if *desc { ord.reverse() } else { ord };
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
                note_blank_amounts(
                    &mut t,
                    all.iter()
                        .filter(|row| row.1.is_none() && row.2.is_none())
                        .count(),
                );
                t.ids = all.into_iter().map(|row| (row.0, None)).collect();
                return Ok(t);
            }
        }
    }
    let party = q.dim_filters.iter().any(|(k, _)| k == "@party");
    let extra = if party {
        format!(",{dims}")
    } else {
        String::new()
    };
    let mut st = c.prepare(&format!(
        "SELECT id,dr,cr,p{extra} FROM entries {hint} WHERE {} ORDER BY {}",
        rules.join(" AND "),
        order.join(",")
    ))?;
    let mut rows = st.query([])?;
    let mut adjust = false;
    let mut blank = 0;
    while let Some(r) = rows.next()? {
        if party && !q.matches_dims(r.get_ref(4)?.as_str()?) {
            continue;
        }
        let dr = r.get::<_, Option<i64>>(1)?;
        let cr = r.get::<_, Option<i64>>(2)?;
        if let Some(d) = q.leading {
            let actual = super::saved::digit(dr, cr);
            if actual == 0 || d != 0 && actual != d {
                continue;
            }
        }
        let id = r.get(0)?;
        t.ids.push((id, running.get(&id).copied()));
        blank += usize::from(dr.is_none() && cr.is_none());
        t.dr += dr.unwrap_or(0) as i128;
        t.cr += cr.unwrap_or(0) as i128;
        adjust |= r.get::<_, i64>(3)? % 100 > 12;
    }
    if is_aux && calculate && t.ids.iter().any(|x| x.1.is_none()) {
        t.opening = None;
        t.note = if q.dim_filters.is_empty() {
            "部分分户缺少唯一原账期初，逐笔余额留空".into()
        } else {
            format!(
                "原账未按{}提供可确认的分户余额",
                q.dim_filters
                    .iter()
                    .map(|x| if x.0 == "@party" {
                        "客商"
                    } else {
                        x.0.as_str()
                    })
                    .collect::<Vec<_>>()
                    .join("、")
            )
        };
    }
    if calculate && q.running_balance == Some(true) && t.ids.iter().any(|x| x.1.is_some()) {
        t.note.push_str(" 逐笔余额按起点及已导入分录滚算");
    }
    if is_aux {
        t.meta["auxSource"] = json!(if q.aux_source.is_empty() {
            "合并"
        } else {
            &q.aux_source
        });
    }
    if adjust {
        t.note.push_str(" 含调整期数据")
    }
    note_blank_amounts(&mut t, blank);
    if q.page == "凭证" && !q.voucher.is_empty() && t.ids.is_empty() {
        t.note = "没有匹配的主账凭证，请核对辅助账来源".into()
    }
    Ok(t)
}
fn note_blank_amounts(t: &mut Table, blank: usize) {
    if blank > 0 {
        t.meta["blankAmounts"] = json!(blank);
        t.note
            .push_str(&format!(" {blank} 行借贷金额空白，未计入合计"));
    }
}

pub fn whole(c: &Connection, t: &Table, indices: impl Iterator<Item = usize>) -> Result<Table> {
    let mut keys = HashSet::new();
    let mut result = Table {
        cols: t.cols.clone(),
        col_keys: t.col_keys.clone(),
        dim_keys: t.dim_keys.clone(),
        lines: true,
        ..Default::default()
    };
    let mut key = c.prepare("SELECT v FROM entries WHERE id=?")?;
    let mut ids = c.prepare("SELECT id FROM entries WHERE k='J' AND v=? ORDER BY id")?;
    for i in indices {
        let v: String = if t.lines {
            key.query_row([t.ids[i].0], |r| r.get(0))?
        } else {
            let j = t
                .keys()
                .iter()
                .position(|k| k == "voucherKey")
                .ok_or_else(|| anyhow::anyhow!("缺少凭证标识"))?;
            t.rows[i][j].clone()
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

pub fn voucher_catalog(c: &Connection, a: &Value) -> Result<Value> {
    let Some(year) = a["year"].as_i64() else {
        return Ok(
            json!({"years":sets(c,"SELECT DISTINCT p/100 FROM entries WHERE k='J' AND p>0 AND no<>'' ORDER BY 1")?.into_iter().map(|r|r[0].parse::<i64>()).collect::<Result<Vec<_>,_>>()?}),
        );
    };
    ensure!((1900..=9999).contains(&year), "年度无效");
    let mut cond = format!(
        "k='J' AND no<>'' AND p BETWEEN {} AND {}",
        year * 100,
        year * 100 + 99
    );
    let list =
        |sql: String| -> Result<Vec<String>> { Ok(sets(c, &sql)?.into_iter().flatten().collect()) };
    let Some(raw) = a["rawp"].as_str() else {
        return Ok(
            json!({"periods":list(format!("SELECT DISTINCT rawp FROM entries WHERE {cond} ORDER BY p,rawp!=CAST(p AS TEXT),rawp"))?}),
        );
    };
    cond += &format!(" AND rawp={}", quote(raw));
    let Some(word) = a["word"].as_str() else {
        return Ok(
            json!({"words":list(format!("SELECT DISTINCT word FROM entries WHERE {cond} ORDER BY word"))?}),
        );
    };
    cond += &format!(" AND word={}", quote(word));
    if let Some(s) = a["search"].as_str() {
        cond += &format!(" AND instr(no,{})>0", quote(s));
    }
    let offset = a["offset"].as_u64().unwrap_or(0).min(i64::MAX as u64);
    let limit = a["limit"].as_u64().unwrap_or(512).clamp(1, 8192);
    let count: i64 = c.query_row(
        &format!("SELECT count(distinct v) FROM entries WHERE {cond}"),
        [],
        |r| r.get(0),
    )?;
    let numbers=sets(c,&format!("SELECT no,v FROM entries WHERE {cond} GROUP BY v ORDER BY no,v LIMIT {limit} OFFSET {offset}"))?.into_iter().map(|r|json!({"no":r[0],"v":r[1]})).collect::<Vec<_>>();
    Ok(json!({"count":count,"numbers":numbers}))
}

#[cfg(test)]
mod 十二轮04联查 {
    use super::*;

    const 客户: &str = "客户:甲";
    const 项目一: &str = "客户:甲；项目:A";
    const 项目二: &str = "客户:甲；项目:B";

    #[test]
    fn 图表配套_按上级检索不更改原科目() {
        let c = 客户月表();
        c.execute_batch("INSERT INTO sources(id,file,sheet) VALUES(1,'测试','表一'); UPDATE entries SET code='1122.01',name='明细甲' WHERE k='J'; UPDATE entries SET k='B' WHERE k='H';").unwrap();
        for word in ["应收账款", "明细甲", "1122.01"] {
            let t = query(
                &c,
                &Query {
                    page: "序时账".into(),
                    search: word.into(),
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(t.len(), 2);
            assert_eq!(t.read(&c, 0, 1).unwrap()[0][3], "明细甲");
        }
    }

    #[test]
    fn 上级同码跨年改名只匹配分录当期名称() {
        let c = 客户月表();
        c.execute_batch("INSERT INTO sources(id,file,sheet) VALUES(1,'测试','表一');
            UPDATE entries SET p=202601,rawp='202601' WHERE p=202502;
            UPDATE entries SET k='B',code='2202',name=CASE p WHEN 202501 THEN '应付账款' ELSE '其他应付款' END WHERE k='H';
            UPDATE entries SET code='220201',name='借款' WHERE k='J';
            INSERT INTO allocation SELECT v,id,id,dr,0,'测试',0 FROM entries WHERE k='J';").unwrap();
        let count = |from, to, word: &str| {
            query(
                &c,
                &Query {
                    page: "序时账".into(),
                    from,
                    to,
                    search: word.into(),
                    ..Default::default()
                },
            )
            .unwrap()
            .len()
        };
        assert_eq!(count(202601, 202601, "应付账款"), 0);
        assert_eq!(count(202501, 202601, "应付账款"), 1);
        assert_eq!(count(202501, 202501, "其他应付款"), 0);
        for word in ["其他应付款", "借款", "220201"] {
            assert_eq!(count(202601, 202601, word), 1);
        }
        assert!(account_names(&c, false)
            .unwrap()
            .as_array()
            .unwrap()
            .contains(&json!(["2202", "其他应付款"])));
        use crate::counterpart::jobs;
        let mut a = json!({"from":202601,"to":202601,"code":"应付账款"});
        assert_eq!(jobs::list(&c, &a).unwrap()["total"], "0");
        a["code"] = json!("借款");
        a["other"] = json!("应付账款");
        assert_eq!(jobs::export_table(&c, &a).unwrap().len(), 0);
        a["other"] = json!("其他应付款");
        assert_eq!(jobs::list(&c, &a).unwrap()["debit"], "40.00");
        c.execute_batch("UPDATE entries SET p=202602 WHERE k='J' AND p=202601")
            .unwrap();
        assert_eq!(count(202602, 202602, "其他应付款"), 1);
        assert_eq!(count(202602, 202602, "应付账款"), 0);
    }

    #[test]
    fn 辅助明细按一级名称检索包含独立辅助和主账挂辅助() {
        let c = 客户月表();
        c.execute_batch(
            "UPDATE entries SET k='A',code='112201',name='甲户' WHERE k='J' AND p=202501;
             UPDATE entries SET code='112202',name='乙户',p=202501,rawp='202501',day='2025-01-01'
             WHERE k='J' AND p=202502;",
        )
        .unwrap();
        let t = query(
            &c,
            &Query {
                page: "辅助明细".into(),
                from: 202501,
                to: 202501,
                search: "应收账款".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!((t.len(), t.dr), (2, 100 * 10000));
    }

    #[test]
    fn 重导后失效余额表不覆盖新凭证科目名称() {
        let c = 客户月表();
        c.execute_batch(
            "UPDATE entries SET code='2202',name='应付账款',cover=-1 WHERE k='H';
             UPDATE entries SET k='B' WHERE k='H' AND p=202501;
             UPDATE entries SET code='220201',name='借款' WHERE k='J' AND p=202501;
             UPDATE entries SET code='2202',name='其他应付款',dr=100000,p=202501,rawp='202501',day='2025-01-01'
             WHERE k='J' AND p=202502;",
        )
        .unwrap();
        let debit = |word: &str| {
            query(
                &c,
                &Query {
                    page: "序时账".into(),
                    search: word.into(),
                    ..Default::default()
                },
            )
            .unwrap()
            .dr
        };
        assert_eq!((debit("应付账款"), debit("其他应付款")), (0, 70 * 10000));
        assert!(account_names(&c, false)
            .unwrap()
            .as_array()
            .unwrap()
            .contains(&json!(["2202", "其他应付款"])));
    }

    #[test]
    fn 目录同期凭证异名标记冲突且优先余额表() {
        let c = 客户月表();
        c.execute_batch("UPDATE entries SET k='J',name='异名' WHERE k='H'")
            .unwrap();
        assert_eq!(
            account_names(&c, false).unwrap(),
            json!([["1122", "科目名称冲突待核"]])
        );
        c.execute_batch("UPDATE entries SET k='B',name='应收款' WHERE name='异名' AND p=202502")
            .unwrap();
        assert_eq!(
            account_names(&c, false).unwrap(),
            json!([["1122", "应收款"]])
        );
    }

    fn 客户月表() -> Connection {
        let mut c = Connection::open_in_memory().unwrap();
        crate::db::resources::tune(&c, 1).unwrap();
        crate::db::migrate(&mut c, false).unwrap();
        for (p, project, opening, dr) in [(202501, 项目一, 500, 60), (202502, 项目二, 560, 40)]
        {
            for (k, ds) in [("H", 客户), ("J", project)] {
                c.execute("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price,day,v,word,no,main,party,memo,fx,ref)
                    VALUES(?1,?2,?2,?2,?2,'1122','应收账款',?3,CASE WHEN ?1='H' THEN ?4 END,?5,0,
                    CASE WHEN ?1='H' THEN ?4+?5 END,1,1,'','','','2025-'||substr(?2,5,2)||'-01',?2,'记','1','','','','','')",
                    params![k,p,ds,opening*10000,dr*10000]).unwrap();
            }
        }
        c
    }

    fn 双击(c: &Connection, q: Value, ds: &str, amounts: [&str; 5]) -> Table {
        let q: Query = serde_json::from_value(q).unwrap();
        let t = query(c, &q).unwrap();
        assert_eq!(t.len(), 1);
        assert_eq!(t.rows[0][3], ds);
        assert_eq!(&t.rows[0][5..10], amounts);
        let meta = &t.row_meta[&t.row_ids[0]];
        // 界面用月份键的首个原始组合填写 aux，跳转时不沿用余额页的维度筛选。
        let mut detail: Query = serde_json::from_value(json!({
            "page":"辅助明细","from":q.from,"to":q.to,"code":t.rows[0][0],"exactCode":true,
            "aux":meta["auxPeriodKeys"][0][1],"exactAux":true,
            "auxKeys":meta["auxKeys"],"auxPeriodKeys":meta["auxPeriodKeys"]
        }))
        .unwrap();
        let t = query(c, &detail).unwrap();
        // 界面会从月份键重新提取组合，客户整行也要得到相同的凭证及余额。
        if !detail.aux_keys.contains(&detail.aux) {
            detail.aux_keys.insert(0, detail.aux.clone());
            let ui = query(c, &detail).unwrap();
            assert_eq!((ui.opening, &ui.ids), (t.opening, &t.ids));
        }
        t
    }

    #[test]
    fn 双击二月唯一发生的项目不分配客户余额() {
        let c = 客户月表();
        let t = 双击(
            &c,
            json!({"page":"辅助余额","from":202502,"to":202502,"dimFilters":[["项目","B"]]}),
            项目二,
            ["", "40.00", "0.00", "", ""],
        );
        assert_eq!((t.len(), t.dr, t.cr), (1, 400000, 0));
        assert_eq!((t.opening, t.ids[0].1), (None, None));
    }

    #[test]
    fn 双击二月客户整行保留客户余额() {
        let c = 客户月表();
        let t = 双击(
            &c,
            json!({"page":"辅助余额","from":202502,"to":202502}),
            客户,
            ["560.00", "40.00", "0.00", "借", "600.00"],
        );
        assert_eq!((t.len(), t.dr, t.cr), (1, 400000, 0));
        assert_eq!((t.opening, t.ids[0].1), (Some(5600000), Some(6000000)));
    }

    #[test]
    fn 单项目累计承接后双击及精确联查保留各笔余额() {
        let c = 客户月表();
        c.execute_batch(
            "UPDATE entries SET dims='客户:甲',dr=0,cr=1000000 WHERE p=202501;
             UPDATE entries SET opening=0,closing=-1000000 WHERE k='H' AND p=202501;
             UPDATE entries SET dims='客户:甲；项目:A',dr=0,cr=2000000 WHERE p=202502;
             UPDATE entries SET firstp=202501,opening=0,cr=3000000,closing=-3000000
             WHERE k='H' AND p=202502",
        )
        .unwrap();
        let t = 双击(
            &c,
            json!({"page":"辅助余额","from":202501,"to":202502}),
            项目一,
            ["0.00", "0.00", "300.00", "贷", "300.00"],
        );
        assert_eq!(t.opening, Some(0));
        assert_eq!(t.ids, [(2, Some(-1000000)), (4, Some(-3000000))]);
        for (ds, id, open, close) in [(客户, 2, 0, -1000000), (项目一, 4, -1000000, -3000000)]
        {
            let q = serde_json::from_value(json!({"page":"辅助明细","from":202501,"to":202502,
                "code":"1122","exactCode":true,"aux":ds,"exactAux":true}))
            .unwrap();
            let t = query(&c, &q).unwrap();
            assert_eq!((t.opening, t.ids), (Some(open), vec![(id, Some(close))]));
        }
    }
}

#[cfg(test)]
mod 十轮交接 {
    use super::*;

    fn 换项目() -> Connection {
        let mut c = Connection::open_in_memory().unwrap();
        crate::db::resources::tune(&c, 1).unwrap();
        crate::db::migrate(&mut c, false).unwrap();
        crate::db::put(&c, balance::OPTION, "1").unwrap();
        for (p, ds, opening, cr) in [
            (202501, "客户:甲；项目:A", 0, 100),
            (202502, "客户:甲", -100, 200),
            (202503, "客户:甲；项目:B", -300, 20),
            (202504, "客户:甲", -320, 10),
            (202505, "客户:甲；项目:B", 0, 20),
        ] {
            for k in ["J", "H"] {
                if k == "H" && p == 202505 {
                    continue;
                }
                c.execute("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price,day,v,word,no,main,party,memo,fx,ref)
                    VALUES(?1,?2,?2,?2,?2,'1122','应收账款',?3,?4,0,?5,?4-?5,1,1,'','','','2025-'||substr(?2,5,2)||'-01',?2,'记','1','','','','','')",
                    params![k,p,ds,opening*10000,cr*10000]).unwrap();
            }
        }
        c.execute_batch("INSERT INTO flows SELECT * FROM monthly")
            .unwrap();
        c
    }

    #[test]
    fn 十轮05_四月仅承接仍有效的项目() {
        let c = 换项目();
        for from in [202501, 202504] {
            let q = Query {
                from,
                to: 202504,
                ..Default::default()
            };
            let t = balance::build(&c, &q, true).unwrap();
            assert_eq!(
                t.rows
                    .iter()
                    .map(|r| crate::reports::signed(r, 8).unwrap().unwrap())
                    .sum::<i64>(),
                -3300000
            );
        }
    }

    #[test]
    fn 十轮05_五月项目重新发生时逐笔与余额同从零算() {
        let c = 换项目();
        let mut q: Query = serde_json::from_value(json!({"page":"辅助明细","from":202501,
            "to":202505,"code":"1122","exactCode":true}))
        .unwrap();
        let t = query(&c, &q).unwrap();
        assert_eq!(
            t.ids.iter().map(|v| v.1).collect::<Vec<_>>(),
            [-100, -300, -320, -330, -20].map(|n| Some(n * 10000))
        );
        q.from = 202505;
        assert_eq!(query(&c, &q).unwrap().ids[0].1, Some(-200000));
        q.page = "辅助余额".into();
        let t = query(&c, &q).unwrap();
        let row = t.rows.iter().find(|r| r[3] == "客户:甲；项目:B").unwrap();
        assert_eq!(crate::reports::signed(row, 8).unwrap(), Some(-200000));
    }
}
