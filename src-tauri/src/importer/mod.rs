#[path = "辅助维度.rs"]
pub(crate) mod dims;
pub mod mapping;
mod matching;
pub mod parse;
pub mod read;
use crate::db::{
    self,
    audit::{self, sets},
};
use crate::reports::导入映射;
use anyhow::{ensure, Context, Result};
use flate2::{read::ZlibDecoder, write::ZlibEncoder, Compression};
use mapping::{identify, Card};
use read::Sheet;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

const MIX: &str = "本软件仅支持单体账套，请先拆分或选定单一主体、单一账簿后再导入";
pub fn message(e: &anyhow::Error) -> String {
    let mut parts = Vec::new();
    for cause in e.chain() {
        let text = cause.to_string();
        if cause.is::<rusqlite::Error>()
            || cause.is::<serde_json::Error>()
            || !text.contains(|c: char| ('一'..='龥').contains(&c))
        {
            parts.push("无法完成导入，请检查文件格式、金额范围和账套读写权限".to_owned());
            break;
        }
        parts.push(text);
    }
    parts.join("，")
}
#[derive(Default)]
pub struct Batch {
    revision: i64,
    pub sheets: Vec<Sheet>,
    pub cards: Vec<Card>,
    pub summary: Value,
    mapping: Vec<导入映射::Review>,
    dimensions: BTreeMap<String, Dimension>,
    pub org: String,
    pub book: String,
}
#[derive(serde::Serialize)]
pub struct Dimension {
    name: String,
    dims: BTreeSet<String>,
    auto: String,
    rule: String,
    attention: bool,
}

pub fn dimensions(c: &Connection, table: &str) -> Result<BTreeMap<String, Dimension>> {
    refresh_dimensions(c, table, "")
}

pub(crate) fn refresh_migrated_dims(c: &Connection) -> Result<()> {
    refresh_dimensions(c,"entries"," AND id IN (SELECT o.id FROM original o JOIN clean x USING(id) WHERE x.dims IS NOT o.dims)")?;
    Ok(())
}

// 同一科目仅接受唯一选择。现金流附加列不替代业务分户。
pub(crate) fn preferences(c: &Connection, table: &str) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for r in sets(c,&format!("WITH ranked AS (
        SELECT code,preferred,preference_rank,max(preference_rank) OVER(PARTITION BY code) best
        FROM {table} WHERE preferred IS NOT NULL
    ) SELECT code,min(preferred) FROM ranked WHERE preference_rank=best GROUP BY code HAVING count(DISTINCT preferred)=1"))?{
        out.insert(r[0].clone(),r[1].clone());
    }
    Ok(out)
}

fn refresh_dimensions(
    c: &Connection,
    table: &str,
    scope: &str,
) -> Result<BTreeMap<String, Dimension>> {
    let inherited = preferences(c, table)?;
    let mut review = BTreeMap::new();
    let mut kinds: HashMap<_, HashSet<String>> = HashMap::new();
    let mut stmt = c.prepare(&format!(
        "SELECT DISTINCT rawp,code,dims FROM {table} WHERE dims!=''"
    ))?;
    let mut data = stmt.query([])?;
    while let Some(r) = data.next()? {
        let key = (r.get::<_, String>(0)?, r.get::<_, String>(1)?);
        let dim: String = r.get(2)?;
        kinds
            .entry(key)
            .or_default()
            .extend(dims::parts(&dim).filter_map(|x| x.split_once(':').map(|v| v.0.to_owned())));
    }
    if kinds.is_empty() {
        return Ok(review);
    }
    let rules = sets(
        c,
        "SELECT substr(key,6),value FROM config WHERE key LIKE 'rule:%'",
    )?
    .into_iter()
    .map(|r| (r[0].clone(), r[1].clone()))
    .collect::<HashMap<_, _>>();
    let id = if table == "stage" { "rowid" } else { "id" };
    let mut stmt = c.prepare(&format!(
        "SELECT {id},rawp,code,name,dims FROM {table} WHERE dims!=''{scope}"
    ))?;
    let mut update = c.prepare(&format!("UPDATE {table} SET main=?,party=? WHERE {id}=?"))?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let key = (r.get::<_, String>(1)?, r.get::<_, String>(2)?);
        let name: String = r.get(3)?;
        let dims: String = r.get(4)?;
        let rule = rules.get(&key.1).map_or("", String::as_str);
        let types = &kinds[&key];
        let inherited_rule = inherited.get(&key.1).map_or("", String::as_str);
        let chosen = if rule.is_empty() {
            inherited_rule
        } else {
            rule
        };
        let (mut a, b) = parse::primary(&key.1, &name, &dims, chosen, types.len());
        if !chosen.is_empty()
            && !dims::parts(&dims).any(|s| s.split_once(':').is_some_and(|(k, _)| k == chosen))
        {
            a.clear()
        }
        if table == "stage" {
            let auto = if inherited_rule.is_empty() {
                parse::automatic(&key.1, &name, &dims, types.len())
            } else {
                inherited_rule.to_owned()
            };
            let item = review.entry(key.1).or_insert_with(|| Dimension {
                name: name.clone(),
                dims: BTreeSet::new(),
                auto: auto.clone(),
                rule: rule.to_owned(),
                attention: false,
            });
            if item.name.is_empty() {
                item.name = name;
            }
            if item.auto != auto {
                item.auto = "待核".into();
            }
            item.attention |= a == "待核" || item.auto == "待核" || !rule.is_empty();
        }
        update.execute(params![
            dims::encode(&a),
            dims::encode(&b),
            r.get::<_, i64>(0)?
        ])?;
    }
    for ((_, code), types) in kinds {
        if let Some(item) = review.get_mut(&code) {
            item.dims.extend(types);
            item.attention |= item.dims.len() > 1 && !inherited.contains_key(&code);
        }
    }
    Ok(review)
}
pub fn raw(c: &Connection, id: i64) -> Result<(Sheet, Card)> {
    let (blob, card): (Vec<u8>, String) =
        c.query_row("SELECT raw,card FROM sources WHERE id=?", [id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    Ok((
        serde_json::from_reader(ZlibDecoder::new(blob.as_slice()))?,
        serde_json::from_str(&card)?,
    ))
}
pub fn history(c: &Connection) -> Result<Value> {
    let templates = sets(c, "SELECT sig,mapping FROM templates")?;
    let mut options = BTreeMap::new();
    for row in &templates {
        let mapping::Template(_, fields, _) = serde_json::from_str(&row[1])?;
        let mut card = Card::default();
        (card.labels, card.fields) = fields.into_iter().unzip();
        // 只生成候选，不改动模板中主动留空的列。
        mapping::paired_headers(&mut card);
        let dims = card
            .fields
            .into_iter()
            .filter(|s| s.starts_with("维度:"))
            .collect::<BTreeSet<_>>();
        options.insert(&row[0], dims);
    }
    Ok(
        json!({"batches":sets(c,"SELECT id,file,sheet,created,sig FROM sources ORDER BY id DESC")?,"templates":templates,"dimensionOptions":options,"history":sets(c,"SELECT id,summary FROM history ORDER BY id DESC LIMIT 20")?,"rules":sets(c,"SELECT substr(key,6),value FROM config WHERE key LIKE 'rule:%'")?}),
    )
}
pub fn clear(c: &Connection) -> Result<()> {
    c.execute_batch("DROP TABLE IF EXISTS temp.stage;DROP TABLE IF EXISTS temp.excluded;DROP TABLE IF EXISTS temp.trial;DROP TABLE IF EXISTS temp.scope;DROP TABLE IF EXISTS temp.revised;")?;
    Ok(())
}
// 行数按原表保留，合计只取末级科目，独立辅助表排除已由明细核平的合计行。
fn preview_amounts(c: &Connection, table: &str, cards: &mut [Card]) -> Result<String> {
    let (mut excluded, groups) = db::balance::aux_subtotals(
        c,
        table,
        "(rawp,firstp) IN (SELECT rawp,firstp FROM scope WHERE k='H')",
    )?;
    if table == "stage" {
        for g in groups.into_values() {
            cards[(-g.src - 1) as usize].aux_groups.push(g.group);
        }
    }
    for period in sets(c, "SELECT DISTINCT p,rawp FROM scope WHERE k='B'")? {
        excluded.extend(audit::excluded_balances(
            c,
            table,
            period[0].parse()?,
            &period[1],
        )?);
    }
    let excluded = json!(excluded);
    let eligible = format!("h.rowid NOT IN (SELECT value FROM json_each('{excluded}'))");
    Ok(["dr", "cr", "closing"]
        .map(|col| {
            format!("printf('%.4f',coalesce(sum(h.{col}) FILTER (WHERE {eligible}),0)/10000.0)")
        })
        .join(","))
}

impl Batch {
    fn revision(c: &Connection) -> Result<i64> {
        Ok(c.query_row("SELECT coalesce(max(id),0) FROM history", [], |r| r.get(0))?)
    }
    pub fn new(c: &Connection, sheets: Vec<Sheet>) -> Result<Self> {
        let cards = sheets
            .iter()
            .map(|s| identify(c, s, 0, 0, false))
            .collect::<Result<_>>()?;
        Ok(Self {
            sheets,
            cards,
            ..Default::default()
        })
    }
    pub fn preview(&mut self, c: &mut Connection) -> Result<Value> {
        self.summary = Value::Null;
        let tx = c.transaction()?;
        clear(&tx)?;
        self.revision = Self::revision(&tx)?;
        tx.execute_batch(
            "CREATE TEMP TABLE stage AS SELECT * FROM entries WHERE 0;
 CREATE TEMP TABLE trial AS SELECT * FROM issues WHERE 0;
 CREATE TEMP TABLE excluded(v TEXT PRIMARY KEY,reason TEXT,src INTEGER,line INTEGER,p INTEGER,rawp TEXT);",
        )?;
        self.org = db::setting(&tx, "单位")?;
        self.book = db::setting(&tx, "账簿")?;
        let mut known = true;
        let mut org_code = db::setting(&tx, "公司编码")?;
        for s in &self.sheets {
            if let Some(h) = &s.handoff {
                parse::single(&mut org_code, &h.meta["公司编码"])?;
            }
        }
        ensure!(self.cards.len() == self.sheets.len(), "工作表已改变");
        for card in &mut self.cards {
            card.error.clear();
            card.aux_groups.clear();
            if !card.matched.is_empty() {
                card.period.clear();
                card.matched.clear();
                card.cumulative = false;
            }
        }
        for (i, (s, card)) in self.sheets.iter().zip(&mut self.cards).enumerate() {
            let mut check = || -> Result<()> {
                // 核算组织和账簿必须检查原始列，不能靠取消映射绕过单体检查。
                let original = mapping::identify(&tx, s, 0, 0, true)?;
                for (j, f) in original
                    .fields
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| matches!(f.as_str(), "公司" | "账簿"))
                {
                    let mut found = String::new();
                    for (line, row) in s
                        .rows
                        .iter()
                        .enumerate()
                        .skip(original.header + original.depth - 1)
                    {
                        if mapping::skip(s, &original, line) {
                            continue;
                        }
                        if let Some(v) = row.get(j).map(|v| v.trim()).filter(|v| {
                            !v.is_empty()
                                && *v != original.labels[j]
                                && !matches!(*v, "合计" | "总计" | "小计")
                        }) {
                            parse::single(&mut found, v)?;
                        }
                    }
                    if f == "公司" {
                        parse::single(&mut self.org, &found)?
                    } else {
                        parse::single(&mut self.book, &found)?
                    }
                }
                parse::single(&mut self.org, &original.org)?;
                parse::single(&mut self.book, &original.book)?;
                if card.kind.is_empty() {
                    known = false;
                    return Ok(());
                }
                ensure!(
                    matches!(card.kind.as_str(), "B" | "H" | "A" | "J")
                        && card.header > 0
                        && card.depth > 0
                        && card.depth <= 8
                        && card.header <= s.rows.len()
                        && card.header + card.depth - 1 <= s.rows.len()
                        && card.fields.len() == card.labels.len(),
                    "请核对表头和列数"
                );
                known &= card.known
                    && card.dimension_note.is_empty()
                    && card.warning.is_empty()
                    && card.format != "HTML"
                    && card.format != "XML"
                    && card.format != "文本"
                    && card
                        .fields
                        .iter()
                        .any(|x| x == "公司" || !card.org.is_empty())
                    && card
                        .fields
                        .iter()
                        .any(|x| x == "账簿" || !card.book.is_empty());
                if matches!(card.kind.as_str(), "J" | "A") {
                    parse::stage(
                        &tx,
                        s,
                        card,
                        -(i as i64 + 1),
                        &mut self.org,
                        &mut self.book,
                        None,
                    )?;
                }
                Ok(())
            };
            if let Err(e) = check() {
                card.error = message(&e);
                anyhow::bail!("{} / {}：{}", s.file, s.sheet, card.error)
            }
        }
        tx.execute_batch(
            "CREATE TEMP TABLE scope AS SELECT DISTINCT k,p,rawp,firstp FROM stage;
 CREATE UNIQUE INDEX temp.sk ON scope(k,rawp,firstp);
 DELETE FROM stage WHERE v IN (SELECT v FROM excluded);",
        )?;
        // 凭证已按状态排除，余额表按原来源编号逐张核对，集中返回待处理项。
        let mut first_error = None;
        for (i, (s, card)) in self.sheets.iter().zip(&mut self.cards).enumerate() {
            if !matches!(card.kind.as_str(), "B" | "H") {
                continue;
            }
            let src = -(i as i64 + 1);
            let result = matching::fill(&tx, s, card)
                .and_then(|_| parse::stage(&tx, s, card, src, &mut self.org, &mut self.book, None));
            if let Err(e) = result {
                card.error = message(&e);
                first_error
                    .get_or_insert_with(|| format!("{} / {}：{}", s.file, s.sheet, card.error));
            }
        }
        if let Some(error) = first_error {
            anyhow::bail!(error)
        }
        tx.execute_batch(
            "CREATE INDEX temp.sp ON stage(k,p,code);
 CREATE INDEX temp.sraw ON stage(k,rawp,code);
 CREATE INDEX temp.sv ON stage(v);",
        )?;
        // 只补同一来源、同一口径的级次明细。已列主行（包括零余额）始终优先。
        let missing="by_level=1 AND (rawp,firstp,code) NOT IN (SELECT rawp,firstp,code FROM stage WHERE k='B')";
        let (skip, _) = db::balance::aux_subtotals(&tx, "stage", missing)?;
        tx.execute_batch(&format!("INSERT INTO stage(k,p,rawp,firstp,cover,included,code,name,src,line,opening,dr,cr,closing,
            dims,main,party,enabled,memo,day,word,no,v,ref,qty,unit,price,fx,extra)
            SELECT 'B',p,rawp,firstp,cover,included,code,max(name),src,min(line),
            CASE WHEN count(opening)=count(*) THEN sum(opening) END,
            CASE WHEN count(coalesce(dr,cr))=count(*) THEN sum(ifnull(dr,0)) END,
            CASE WHEN count(coalesce(dr,cr))=count(*) THEN sum(ifnull(cr,0)) END,
            CASE WHEN count(closing)=count(*) THEN sum(closing) END,
            '','','','是','按原表辅助明细汇总','','','','','','','','','',''
            FROM stage WHERE k='H' AND {missing} AND rowid NOT IN (SELECT value FROM json_each('{}'))
            GROUP BY rawp,firstp,code
            HAVING count(DISTINCT src)=1 AND count(DISTINCT json_array(cover,included))=1
            AND count(DISTINCT line)=count(*) AND count(DISTINCT nullif(name,''))<=1;
            INSERT INTO scope SELECT DISTINCT k,p,rawp,firstp FROM stage WHERE k IN ('B','H');",json!(skip)))?;
        self.dimensions = dimensions(&tx, "stage")?;
        let same = sets(
            &tx,
            "SELECT rawp,v FROM stage WHERE k='J' GROUP BY rawp,v HAVING min(src)!=max(src) LIMIT 1",
        )?;
        if let Some(row) = same.first() {
            anyhow::bail!("{} 期间多张原表含同一凭证，请检查是否重复选择", row[0]);
        }
        let duplicates = sets(
            &tx,
            "SELECT k,rawp,code FROM stage WHERE k='B' GROUP BY rawp,firstp,code HAVING count(*)>1 LIMIT 1",
        )?;
        if let Some(row) = duplicates.first() {
            anyhow::bail!(
                "{} 期间科目 {} 的余额重复，请选择一个版本或检查辅助列",
                row[1],
                row[2]
            );
        }
        let stage_amounts = preview_amounts(&tx, "stage", &mut self.cards)?;
        known &= self.cards.iter().all(|c| c.aux_groups.is_empty());
        let periods = sets(&tx, "SELECT DISTINCT p FROM scope ORDER BY p")?;
        ensure!(
            !periods.is_empty(),
            "未识别到有效账表，请选择工作表并指定表头"
        );
        let overlap=sets(&tx,&format!("SELECT s.k,s.rawp,count(*),{},s.firstp FROM scope s JOIN entries h ON h.k=s.k AND h.rawp=s.rawp AND s.firstp=h.firstp GROUP BY s.k,s.rawp,s.firstp",preview_amounts(&tx,"entries",&mut [])?))?;
        let cumulative=sets(&tx,"SELECT DISTINCT s.k,s.firstp,s.rawp,e.rawp FROM stage s JOIN entries e ON s.k=e.k AND e.p BETWEEN s.firstp AND s.p-1 AND e.firstp=s.firstp AND e.p>e.firstp WHERE s.firstp<s.p AND s.p%100<=12 AND s.k IN ('B','H')")?;
        let changes = if overlap.is_empty() {
            vec![]
        } else {
            // 原表与新表按业务内容分组，保留真实重复行的出现次数，避免两张大表逐行互找。
            let identity="json_array(day,word,no,code,name,memo,dr,cr,opening,closing,dims,qty,unit,price,fx,ref,cover,firstp,included)";
            sets(&tx,&format!("WITH versions AS (
                SELECT k,rawp,firstp,{identity} AS value,1 AS n FROM entries WHERE (k,rawp,firstp) IN (SELECT k,rawp,firstp FROM scope)
                UNION ALL SELECT k,rawp,firstp,{identity},-1 FROM stage
            ), delta AS (SELECT k,rawp,firstp,value,sum(n) AS d FROM versions GROUP BY k,rawp,firstp,value)
            SELECT k,rawp,sum(max(d,0)),sum(max(-d,0)),firstp FROM delta GROUP BY k,rawp,firstp"))?
        };
        let totals = sets(
            &tx,
            &format!(
                "SELECT k,rawp,count(*),{},-src,firstp,cover,included FROM stage h GROUP BY k,rawp,firstp,src ORDER BY p,firstp",
                stage_amounts
            ),
        )?;
        // 预览与提交读取同一份原始文本，红冲尾数和年初表头不能在试算时丢失。
        tx.execute_batch("SAVEPOINT source_cards")?;
        for (i, (sheet, card)) in self.sheets.iter().zip(&self.cards).enumerate() {
            if card.kind.is_empty() {
                continue;
            }
            let mut zip = ZlibEncoder::new(Vec::new(), Compression::fast());
            serde_json::to_writer(&mut zip, sheet)?;
            tx.execute(
                "INSERT INTO sources(id,file,sheet,sig,card,raw) VALUES(?,?,?,?,?,?)",
                params![
                    -(i as i64 + 1),
                    sheet.file,
                    sheet.sheet,
                    card.sig,
                    serde_json::to_string(card)?,
                    zip.finish()?
                ],
            )?;
        }
        let mut modes = json!({});
        for mode in ["更新", "补新"] {
            if mode == "补新" && overlap.is_empty() {
                modes[mode] = modes["更新"].clone();
                continue;
            }
            tx.execute_batch("SAVEPOINT preview_mode")?;
            let affected = Self::select(&tx, mode, &json!(changes))?;
            if !affected.is_empty() {
                modes[mode] = Self::apply(&tx, mode, affected, &BTreeMap::new())?;
            }
            tx.execute_batch("ROLLBACK TO preview_mode; RELEASE preview_mode")?;
        }
        tx.execute_batch("ROLLBACK TO source_cards;RELEASE source_cards")?;
        let failed = modes["更新"]["failed"].as_i64().unwrap_or_default();
        let issues = &modes["更新"]["checks"];
        let excluded = sets(&tx, "SELECT reason,count(*) FROM excluded GROUP BY reason")?;
        let uncertain:i64=tx.query_row("SELECT count(*) FROM stage WHERE (k IN ('J','A') AND (day='' OR dr IS NULL AND cr IS NULL)) ",[],|r|r.get(0))?;
        let missing=sets(&tx,"SELECT src,line FROM stage WHERE k IN ('J','A') AND dr IS NULL AND cr IS NULL AND qty='' LIMIT 1")?;
        if let Some(row) = missing.first() {
            anyhow::bail!(
                "来源 {} 第 {} 行本位币金额为空，请检查映射",
                row[0].trim_start_matches('-'),
                row[1]
            )
        }
        self.mapping = 导入映射::review(&tx)?;
        let account_names = db::query::account_names(&tx, true)?;
        let direct = known
            && self.mapping.is_empty()
            && !self.org.is_empty()
            && !self.book.is_empty()
            && overlap.is_empty()
            && cumulative.is_empty()
            && failed == 0
            && uncertain == 0;
        tx.commit()?;
        self.summary = json!({"modes":modes,"org":self.org,"book":self.book,"overlap":overlap,"changes":changes,"cumulative":cumulative,"totals":totals,"checks":issues,"failed":failed,"excluded":excluded,"direct":direct,"uncertain":uncertain});
        let mut preview = self.summary.clone();
        preview["accountNames"] = account_names;
        preview["mapping"] = json!(self.mapping);
        preview["dimensions"] = json!(self.dimensions);
        Ok(preview)
    }
    fn select(tx: &Connection, mode: &str, changes: &Value) -> Result<BTreeSet<i64>> {
        tx.execute_batch("CREATE TEMP TABLE IF NOT EXISTS revised(k TEXT,rawp TEXT,firstp INTEGER,PRIMARY KEY(k,rawp,firstp)); DELETE FROM revised;")?;
        if mode == "更新" {
            if let Some(changes) = changes.as_array() {
                for row in changes {
                    if row[2] != "0" || row[3] != "0" {
                        tx.execute(
                            "INSERT OR IGNORE INTO revised SELECT ?1,?2,?3 WHERE EXISTS(SELECT 1 FROM entries WHERE k=?1 AND rawp=?2 AND firstp=?3)",
                            params![row[0].as_str(), row[1].as_str(),row[4].as_str()],
                        )?;
                    }
                }
            }
        }
        if mode == "补新" {
            tx.execute_batch("DELETE FROM scope AS s WHERE EXISTS(SELECT 1 FROM entries e WHERE e.k=s.k AND e.rawp=s.rawp AND e.firstp=s.firstp);
 DELETE FROM stage AS s WHERE NOT EXISTS(SELECT 1 FROM scope a WHERE a.k=s.k AND a.rawp=s.rawp AND a.firstp=s.firstp);")?;
        }
        let mut affected = BTreeSet::new();
        for r in sets(&tx, "SELECT DISTINCT p FROM scope")? {
            affected.insert(r[0].parse::<i64>().ok().context("账表期间无效")?);
        }
        Ok(affected)
    }
    fn apply(
        tx: &Connection,
        mode: &str,
        mut affected: BTreeSet<i64>,
        rules: &BTreeMap<String, String>,
    ) -> Result<Value> {
        if mode == "更新" {
            audit::suspend_duplicates(&tx)?;
        }
        let before = audit::affected_marks(tx)?;
        crate::closing::before(&tx)?;
        // 只有替换旧分录才使已经覆盖该期的余额失效。新余额随后再写入。
        tx.execute_batch("UPDATE entries AS b SET cover=-1 WHERE k IN ('B','H') AND EXISTS(
 SELECT 1 FROM revised s JOIN scope t USING(k,rawp,firstp)
 WHERE s.k=CASE b.k WHEN 'B' THEN 'J' ELSE 'A' END
 AND (s.rawp=b.rawp OR (t.p BETWEEN b.firstp AND max(b.p,b.cover) AND t.rawp=CAST(t.p AS TEXT) AND (t.p%100<=12 OR b.cover>b.p))
 OR s.rawp IN (SELECT value FROM json_each(b.included))));
 DELETE FROM issues WHERE item='状态排除' AND rawp IN (SELECT rawp FROM scope WHERE k='J');
 INSERT INTO issues(p,item,result,code,v,src,line,rawp,status,group_key,raw_period) SELECT p,'状态排除',reason,'',v,src,line,rawp,'说明',json_array(rawp,v),rawp FROM excluded WHERE rawp IN (SELECT rawp FROM scope);
 DELETE FROM entries WHERE (k,rawp,firstp) IN (SELECT k,rawp,firstp FROM scope);
 INSERT INTO entries SELECT * FROM stage ORDER BY rowid;
 DELETE FROM flows WHERE rawp IN (SELECT rawp FROM scope WHERE k='J');
 INSERT INTO flows SELECT * FROM monthly WHERE rawp IN (SELECT rawp FROM scope WHERE k='J');")?;
        for row in sets(&tx,"SELECT DISTINCT p FROM entries WHERE k IN ('B','H') AND p/100 IN (SELECT p/100 FROM scope)")?{affected.insert(row[0].parse().ok().context("账表期间无效")?);}
        if !rules.is_empty() {
            dimensions(&tx, "entries")?;
            // 规则按账套保存，同科目的旧月份也要同步刷新辅助待核提示。
            let mut periods =
                tx.prepare("SELECT DISTINCT p FROM entries WHERE code=? AND dims!=''")?;
            for code in rules.keys() {
                for p in periods.query_map([code], |row| row.get::<_, i64>(0))? {
                    affected.insert(p?);
                }
            }
        }
        audit::link(tx, &affected, false)?;
        // 人工记录的来源签名含独立辅助明细，必须先恢复主辅关联。
        crate::closing::after(&tx)?;
        audit::supplement_marks(tx, &before)?;
        if mode == "更新" {
            audit::restore(&tx)?;
        }

        audit::refresh(tx, &affected)?;
        let list = affected
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        tx.execute_batch(&format!("DELETE FROM trial;INSERT INTO trial SELECT * FROM issues WHERE p IN ({list}) OR (item IN ('跨年衔接','辅助跨年衔接') AND (p/100 IN(SELECT p/100 FROM scope) OR p/100-1 IN(SELECT p/100 FROM scope)))"))?;
        let issues=sets(tx,"SELECT rawp,item,result,code,v,-src,line,status,group_key,row_count,dr_delta,cr_delta FROM trial ORDER BY status IN ('有差异','待核实') DESC,p LIMIT 150")?;
        // 卡片只预览前 150 行，分类数量仍按全部事项统计。
        let breakdown = sets(tx,"SELECT item,count(DISTINCT group_key) FROM trial WHERE status IN ('有差异','待核实') GROUP BY item ORDER BY 2 DESC,item")?;
        let failed = breakdown
            .iter()
            .map(|r| r[1].parse::<i64>())
            .sum::<Result<i64, _>>()?;
        let checks=sets(tx,"SELECT p,item,status,count(*),sum(dr_delta),sum(cr_delta) FROM trial GROUP BY p,item,status ORDER BY p,item,status")?;
        let amounts=sets(tx,"SELECT k,p/100,sum(dr),sum(cr),count(*) FROM entries WHERE p/100 IN(SELECT p/100 FROM scope) AND k IN ('J','A') GROUP BY k,p/100 ORDER BY k,p/100")?;
        let saved=sets(tx,"SELECT k,rawp,firstp,count(*),sum(dr),sum(cr),sum(opening),sum(closing) FROM stage GROUP BY k,rawp,firstp ORDER BY k,rawp,firstp")?;
        Ok(
            json!({"audit":checks,"checks":issues,"failed":failed,"breakdown":breakdown,"amounts":amounts,"saved":saved}),
        )
    }
    #[cfg(test)]
    pub fn commit(&self, c: &mut Connection, mode: &str) -> Result<Value> {
        self.commit_with_rules(c, mode, &BTreeMap::new(), &[], true)
    }
    pub fn commit_with_rules(
        &self,
        c: &mut Connection,
        mode: &str,
        rules: &BTreeMap<String, String>,
        choices: &[导入映射::Choice],
        defer: bool,
    ) -> Result<Value> {
        ensure!(
            !self.summary.is_null() && matches!(mode, "补新" | "更新"),
            "请先重新试算并确认更新范围"
        );
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        ensure!(
            Self::revision(&tx)? == self.revision,
            "试算后账套已有其他导入，请重新试算并确认差异"
        );
        for (key, value) in [("单位", &self.org), ("账簿", &self.book)] {
            parse::single(&mut db::setting(&tx, key)?, value)?;
        }
        let affected = Self::select(&tx, mode, &self.summary["changes"])?;
        ensure!(!affected.is_empty(), "没有可补入的新期间，原账未变");
        let unmapped = 导入映射::save(&tx, &self.mapping, choices, defer, mode == "补新")?;
        if let Some(code) = self
            .sheets
            .iter()
            .filter_map(|s| s.handoff.as_ref())
            .map(|h| &h.meta["公司编码"])
            .find(|v| !v.is_empty())
        {
            db::put(&tx, "公司编码", code)?;
        }
        db::put(&tx, "单位", &self.org)?;
        db::put(&tx, "账簿", &self.book)?;
        for (code, dim) in rules {
            let item = self
                .dimensions
                .get(code)
                .context("科目不在本批辅助核算范围内")?;
            ensure!(
                dim.is_empty() || item.dims.contains(dim),
                "请核对科目 {code} 的辅助维度"
            );
            let key = format!("rule:{code}");
            ensure!(
                db::setting(&tx, &key)? == item.rule,
                "主维度已改变，请重新试算"
            );
            db::put(&tx, &key, dim)?;
        }
        for (i, (s, card)) in self.sheets.iter().zip(&self.cards).enumerate() {
            if card.kind.is_empty() {
                continue;
            }
            let mut zip = ZlibEncoder::new(Vec::new(), Compression::fast());
            serde_json::to_writer(&mut zip, s)?;
            tx.execute(
                "INSERT INTO sources(file,sheet,sig,card,raw) VALUES(?,?,?,?,?)",
                params![
                    s.file,
                    s.sheet,
                    card.sig,
                    serde_json::to_string(card)?,
                    zip.finish()?
                ],
            )?;
            let id = tx.last_insert_rowid();
            let src = -(i as i64 + 1);
            tx.execute("UPDATE stage SET src=? WHERE src=?", params![id, src])?;
            tx.execute("UPDATE excluded SET src=? WHERE src=?", params![id, src])?;
            tx.execute(
                "INSERT OR REPLACE INTO templates VALUES(?,?)",
                params![card.sig, mapping::template(card)?],
            )?;
        }
        let actual = Self::apply(&tx, mode, affected, rules)?;
        let expected = &self.summary["modes"][mode];
        ensure!(
            expected["amounts"] == actual["amounts"]
                && expected["saved"] == actual["saved"]
                && (!rules.is_empty() || expected["audit"] == actual["audit"]),
            "试算与提交范围或金额不一致，请重新试算"
        );
        let mut result = self.summary.clone();
        result["mode"] = json!(mode);
        result["failed"] = actual["failed"].clone();
        result["checks"] = actual["checks"].clone();
        result["unmapped"] = json!(unmapped);
        result["saved"] = json!(sets(
            &tx,
            "SELECT k,rawp,count(*) FROM stage GROUP BY k,rawp"
        )?);
        result["pending"] =
            json!(tx.query_row("SELECT count(*) FROM pending", [], |r| r.get::<_, i64>(0))?);
        tx.execute(
            "INSERT INTO history(summary) VALUES(?)",
            [result.to_string()],
        )?;
        clear(&tx)?;
        tx.commit()?;
        Ok(result)
    }
}
