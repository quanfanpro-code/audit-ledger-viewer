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
    c.execute_batch("DROP TABLE IF EXISTS temp.stage;DROP TABLE IF EXISTS temp.excluded;DROP TABLE IF EXISTS temp.trial;DROP TABLE IF EXISTS temp.scope;DROP TABLE IF EXISTS temp.revised;DROP TABLE IF EXISTS temp.conflicted;DROP TABLE IF EXISTS temp.retained;DROP TABLE IF EXISTS temp.withdrawn;")?;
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

pub(crate) fn read_identity(
    original: &Card,
    s: &Sheet,
    org: &mut String,
    book: &mut String,
    org_code: &mut String,
) -> Result<()> {
    if let Some(h) = &s.handoff {
        parse::single(org_code, &h.meta["公司编码"])?;
    }
    // 核算组织和账簿必须检查原始列，不能靠取消映射绕过单体检查。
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
            if mapping::skip(s, original, line) {
                continue;
            }
            if let Some(v) = row.get(j).map(|v| v.trim()).filter(|v| {
                !v.is_empty() && *v != original.labels[j] && !matches!(*v, "合计" | "总计" | "小计")
            }) {
                parse::single(&mut found, v)?;
            }
        }
        if f == "公司" {
            parse::single(org, &found)?
        } else {
            parse::single(book, &found)?
        }
    }
    parse::single(org, &original.org)?;
    parse::single(book, &original.book)?;
    Ok(())
}

impl Batch {
    // 重复按整张凭证或同一科目、分户的整组原行核对，保留组内重复行的真实次数。
    fn versions(&self, tx: &Connection) -> Result<Vec<Vec<String>>> {
        tx.execute_batch("CREATE TEMP TABLE conflicted(k TEXT,rawp TEXT,firstp INTEGER,object TEXT,PRIMARY KEY(k,rawp,firstp,object))")?;
        let mut result = vec![];
        let mut omit = vec![];
        let mut stmt=tx.prepare("WITH keyed AS (
            SELECT rowid AS rowid,*,CASE WHEN k IN ('J','A') THEN v ELSE code END AS object,
                CASE WHEN k='H' THEN dims ELSE '' END AS dim_key FROM stage
        ), shared AS (
            SELECT k,rawp,firstp,object,dim_key FROM keyed GROUP BY 1,2,3,4,5
            HAVING min(src)<>max(src) OR count(*)>1 AND (k='B' OR k='H' AND
                (count(DISTINCT line)<>count(*) OR count(DISTINCT json_array(p,cover,included))<>1
                OR dims='' AND min(coalesce(by_level,0))=0 OR unparsed_dims(dims)))
        ) SELECT k,rawp,firstp,object,dim_key,
            json_group_array(json_array(rowid,src,line,dr,cr,day,code,dims,ref,cover,included) ORDER BY src DESC,line),
            count(DISTINCT line)<count(*) AND min(src)=max(src)
                OR k='H' AND (dims='' AND min(coalesce(by_level,0))=0 OR unparsed_dims(dims))
            FROM keyed WHERE (k,rawp,firstp,object,dim_key) IN shared GROUP BY 1,2,3,4,5")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let k: String = row.get(0)?;
            let rawp: String = row.get(1)?;
            let first: i64 = row.get(2)?;
            let key: String = row.get(3)?;
            let object: String = row.get(4)?;
            let invalid: bool = row.get(6)?;
            type Line = (
                i64,
                i64,
                usize,
                Option<i64>,
                Option<i64>,
                String,
                String,
                String,
                String,
                i64,
                String,
            );
            let lines: Vec<Line> = serde_json::from_str(row.get_ref(5)?.as_str()?)?;
            let mut sources = vec![];
            let mut versions = BTreeSet::new();
            let mut posted = HashSet::new();
            let mut net = 0i128;
            let mut split = matches!(k.as_str(), "J" | "A");
            let mut repeated = vec![];
            for page in lines.chunk_by(|a, b| a.1 == b.1) {
                let src = (-page[0].1) as usize;
                sources.push(src.to_string());
                let card = &self.cards[src - 1];
                let sheet = &self.sheets[src - 1];
                let mut signature = page
                    .iter()
                    .map(|x| (&sheet.rows[x.2 - 1], x.9, &x.10))
                    .collect::<Vec<_>>();
                signature.sort_unstable();
                if !versions.insert((&card.fields, card.cumulative, signature)) {
                    repeated.extend(page.iter().map(|v| v.0));
                    continue;
                }
                if split {
                    let amount = page
                        .iter()
                        .map(|x| {
                            i128::from(x.3.unwrap_or_default())
                                - i128::from(x.4.unwrap_or_default())
                        })
                        .sum::<i128>();
                    net += amount;
                    split &= amount != 0
                        && page
                            .iter()
                            .all(|x| !posted.contains(&(&x.5, &x.6, x.3, x.4, &x.7, &x.8)));
                    posted.extend(page.iter().map(|x| (&x.5, &x.6, x.3, x.4, &x.7, &x.8)));
                }
            }
            let message =
                if invalid || sources.len() == 1 || versions.len() > 1 && !(split && net == 0) {
                    omit.extend(lines.iter().map(|x| x.0));
                    tx.execute(
                        "INSERT OR IGNORE INTO conflicted VALUES(?,?,?,?)",
                        params![k, rawp, first, key],
                    )?;
                    "版本冲突，暂不计入"
                } else if !repeated.is_empty() {
                    omit.extend(repeated);
                    "相同版本仅计一次"
                } else {
                    continue;
                };
            let label = if object.is_empty() {
                key
            } else {
                format!("{key} {}", dims::decode(&object))
            };
            result.push(vec![k, rawp, label, sources.join(","), message.to_owned()]);
        }
        if !omit.is_empty() {
            tx.execute(
                "DELETE FROM stage WHERE rowid IN (SELECT value FROM json_each(?))",
                [serde_json::to_string(&omit)?],
            )?;
        }
        Ok(result)
    }
    fn revision(c: &Connection) -> Result<i64> {
        Ok(c.query_row("SELECT coalesce(max(id),0) FROM history", [], |r| r.get(0))?)
    }
    pub fn new(c: &Connection, sheets: Vec<Sheet>) -> Result<Self> {
        let cards = sheets
            .iter()
            .map(|s| {
                if s.rows.is_empty() {
                    return Ok(Card {
                        file: s.file.clone(),
                        sheet: s.sheet.clone(),
                        format: s.format.clone(),
                        warning: s.notice.clone(),
                        ..Default::default()
                    });
                }
                identify(c, s, 0, 0, false)
            })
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
 CREATE TEMP TABLE excluded(v TEXT,reason TEXT,src INTEGER,line INTEGER,p INTEGER,rawp TEXT,PRIMARY KEY(src,line));",
        )?;
        self.org = db::setting(&tx, "单位")?;
        self.book = db::setting(&tx, "账簿")?;
        let mut known = true;
        let mut org_code = db::setting(&tx, "公司编码")?;
        ensure!(self.cards.len() == self.sheets.len(), "工作表已改变");
        let mut batch_keys=std::collections::BTreeMap::new();
        for handoff in self.sheets.iter().filter_map(|s|s.handoff.as_ref()){
            let m=&handoff.meta;
            let id=(&m["公司名称"],&m["账簿名称"],&m["年度"]);
            if let Some(old)=batch_keys.insert(id,&m["生成批次"]){
                ensure!(old==&m["生成批次"],"同一账簿同年混入不同生成批次");
            }
        }
        let mut first_error = None;
        for (i, (s, card)) in self.sheets.iter().zip(&mut self.cards).enumerate() {
            card.error.clear();
            card.aux_groups.clear();
            card.skipped.clear();
            card.status_conflicts.clear();
            card.date_conflicts.clear();
            if card.kind.is_empty() {
                known &= s.optional;
                continue;
            }
            if card.period.is_empty() && !card.year.is_empty() {
                card.period = card.year.clone();
                card.matched = format!(
                    "年度 {}{}",
                    card.year,
                    if card.cumulative { " 年度累计" } else { "" }
                );
            }
            let before = (self.org.clone(), self.book.clone(), org_code.clone());
            tx.execute_batch("SAVEPOINT one_sheet")?;
            let mut check = || -> Result<()> {
                let original = mapping::identify(&tx, s, 0, 0, true)?;
                read_identity(&original, s, &mut self.org, &mut self.book, &mut org_code)?;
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
                parse::stage(
                    &tx,
                    s,
                    &card.clone(),
                    -(i as i64 + 1),
                    &mut self.org,
                    &mut self.book,
                    Some(card),
                )
            };
            if let Err(e) = check() {
                tx.execute_batch("ROLLBACK TO one_sheet")?;
                (self.org, self.book, org_code) = before;
                card.error = message(&e);
                let why = format!("{} / {}：{}", s.file, s.sheet, card.error);
                if s.handoff.is_some() || card.error.contains(MIX) || e.is::<rusqlite::Error>() {
                    anyhow::bail!(why);
                }
                first_error.get_or_insert(why);
                known = false;
            }
            tx.execute_batch("RELEASE one_sheet")?;
        }
        tx.execute_batch(
            "CREATE INDEX temp.sp ON stage(k,p,code);
 CREATE INDEX temp.sraw ON stage(k,rawp,code);
 CREATE INDEX temp.sv ON stage(v);
 CREATE TEMP TABLE scope AS SELECT DISTINCT k,p,rawp,firstp FROM stage;
 CREATE UNIQUE INDEX temp.sk ON scope(k,rawp,firstp);",
        )?;
        if let Some(error) = first_error {
            ensure!(
                tx.query_row("SELECT EXISTS(SELECT 1 FROM stage)", [], |r| r
                    .get::<_, bool>(0))?,
                "{error}"
            );
        }
        // 凭证状态只影响对应行，混合状态另列体检。保留原始来源用于查阅和重导。
        for row in sets(
            &tx,
            "SELECT DISTINCT -s.src,s.line FROM stage s JOIN (
            SELECT a.k,a.v FROM stage a JOIN excluded x USING(src,line)
            WHERE EXISTS(SELECT 1 FROM stage b WHERE b.k=a.k AND b.v=a.v
                AND NOT EXISTS(SELECT 1 FROM excluded e WHERE e.src=b.src AND e.line=b.line))
        ) clash USING(k,v) UNION SELECT -src,line FROM excluded WHERE reason IN ('状态冲突','状态待核') ORDER BY 1,2",
        )? {
            self.cards[row[0].parse::<usize>()? - 1]
                .status_conflicts
                .push(row[1].parse()?);
        }
        // 只把整张明确停记且能唯一对应原凭证的键交给更新模式，不能扩大成整月替换。
        tx.execute_batch("CREATE TEMP TABLE withdrawn AS
            WITH inactive AS (
                SELECT s.k,s.p,s.rawp,s.firstp,s.v,s.word||s.no label,s.src,count(*) n,min(s.day) day,
                    s.no<>'' AND count(DISTINCT s.day)=1 AND count(DISTINCT s.src)=1
                    AND min(x.reason IN ('作废','已撤销过账','未过账','未记账')) valid
                FROM stage s JOIN excluded x USING(src,line)
                GROUP BY s.k,s.rawp,s.firstp,s.v
                HAVING count(*)=(SELECT count(*) FROM stage a WHERE a.k=s.k AND a.v=s.v)
            )
            SELECT a.*,a.valid AND count(e.id)=a.n AND min(e.day=a.day)=1 matched
            FROM inactive a LEFT JOIN entries e ON e.k=a.k AND e.rawp=a.rawp AND e.firstp=a.firstp AND e.v=a.v
            WHERE EXISTS(SELECT 1 FROM entries old WHERE old.k=a.k AND old.rawp=a.rawp AND old.firstp=a.firstp)
            GROUP BY a.k,a.rawp,a.firstp,a.v;
            DELETE FROM stage WHERE (src,line) IN (SELECT src,line FROM excluded)")?;
        let void_updates = sets(
            &tx,
            "SELECT k,rawp,label,n FROM withdrawn WHERE matched ORDER BY rawp,k,label",
        )?;
        for row in sets(&tx, "SELECT DISTINCT -src FROM withdrawn WHERE NOT matched")? {
            let card = &mut self.cards[row[0].parse::<usize>()? - 1];
            let text = "有未计入分录的状态或来源无法唯一对应旧凭证，保留原记录。";
            if !card.warning.contains(text) {
                card.warning.push_str(text);
            }
        }
        let duplicates = self.versions(&tx)?;
        {
            tx.execute_batch("CREATE INDEX temp.stage_source ON stage(src,line)")?;
            let mut save=tx.prepare("UPDATE stage SET row_role=?,parent_code=?,scope_group=?,coverage=?,origin=?,level_basis=?,parent_state=?,original_sides=?,gap=? WHERE src=? AND line=? AND k=?")?;
            for (index,s) in self.sheets.iter().enumerate(){
                if let Some(h)=&s.handoff{
                    for (i,r) in h.identities.iter().enumerate().skip(1){
                        let kind=if r[0]=="科目汇总"{"B"}else{"H"};
                        let mut sides=String::new();
                        if !r[8].is_empty(){
                            let mut values:[i64;6]=serde_json::from_str(&r[8])?;
                            let precision:u32=h.meta["金额精度"].parse()?;
                            for v in &mut values{
                                let scaled=i128::from(*v)*10000;
                                let base=10i128.pow(precision);
                                ensure!(scaled%base==0,"原始双边金额无法无损保存");
                                *v=i64::try_from(scaled/base)?;
                            }
                            sides=serde_json::to_string(&values)?;
                        }
                        let n=save.execute(rusqlite::params![r[0],r[1],r[3],r[4],r[5],r[6],r[7],sides,r[9],-(index as i64+1),i+1,kind])?;
                        ensure!(n==1,"{} 第{}行未唯一写入，已停止建账",s.file,i+1);
                    }
                }
            }
        }
        // 只补同一来源、同一口径的级次明细。已列主行（包括零余额）始终优先。
        let sources = self
            .cards
            .iter()
            .enumerate()
            .filter(|(_, c)| c.kind == "B")
            .map(|(i, _)| -(i as i64 + 1))
            .collect::<Vec<_>>();
        let filter = format!("src IN (SELECT value FROM json_each('{}')) AND (rawp,firstp,code) NOT IN (SELECT rawp,firstp,code FROM stage WHERE k='B' UNION SELECT rawp,firstp,object FROM conflicted WHERE k IN ('B','H'))",json!(sources));
        let missing = filter.as_str();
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
            INSERT OR IGNORE INTO scope SELECT DISTINCT k,p,rawp,firstp FROM stage WHERE k IN ('B','H');",json!(skip)))?;
        // 有冲突的期间只更新已确定的键，未提供或未确定的原有记录保持不动。
        tx.execute_batch(
            "CREATE TEMP TABLE retained(id INTEGER PRIMARY KEY);
            INSERT INTO retained SELECT e.id FROM entries e
            WHERE (e.k,e.rawp,e.firstp) IN (SELECT k,rawp,firstp FROM conflicted UNION SELECT k,rawp,firstp FROM withdrawn)
            AND (e.k,e.rawp,e.firstp,e.v) NOT IN (SELECT k,rawp,firstp,v FROM withdrawn WHERE matched)
            AND (e.k,e.rawp,e.firstp,CASE WHEN e.k IN ('J','A') THEN e.v ELSE e.code END,
                CASE WHEN e.k='H' THEN coalesce(e.dims,'') ELSE '' END) NOT IN
                (SELECT k,rawp,firstp,CASE WHEN k IN ('J','A') THEN v ELSE code END,
                    CASE WHEN k='H' THEN dims ELSE '' END FROM stage)",
        )?;
        let protected = sets(&tx,"SELECT e.k,e.rawp,count(*) FROM entries e JOIN scope s USING(k,rawp,firstp)
            WHERE e.id IN (SELECT id FROM retained) OR (s.k,s.rawp,s.firstp) NOT IN
            (SELECT k,rawp,firstp FROM stage UNION SELECT k,rawp,firstp FROM withdrawn WHERE matched)
            GROUP BY e.k,e.rawp")?;
        let periods = sets(&tx, "SELECT DISTINCT p FROM scope ORDER BY p")?;
        tx.execute_batch(
            "DELETE FROM scope WHERE (k,rawp,firstp) NOT IN (SELECT k,rawp,firstp FROM stage UNION SELECT k,rawp,firstp FROM withdrawn WHERE matched)",
        )?;
        self.dimensions = dimensions(&tx, "stage")?;
        let stage_amounts = preview_amounts(&tx, "stage", &mut self.cards)?;
        known &= self.cards.iter().all(|c| c.aux_groups.is_empty());
        ensure!(
            !periods.is_empty(),
            "未识别到有效账表，请选择工作表并指定表头"
        );
        let overlap=sets(&tx,&format!("SELECT s.k,s.rawp,count(*),{},s.firstp FROM scope s JOIN entries h ON h.k=s.k AND h.rawp=s.rawp AND s.firstp=h.firstp WHERE h.id NOT IN (SELECT id FROM retained) GROUP BY s.k,s.rawp,s.firstp",preview_amounts(&tx,"entries",&mut [])?))?;
        let cumulative=sets(&tx,"SELECT DISTINCT s.k,s.firstp,s.rawp,e.rawp FROM stage s JOIN entries e ON s.k=e.k AND e.p BETWEEN s.firstp AND s.p-1 AND e.firstp=s.firstp AND e.p>e.firstp WHERE s.firstp<s.p AND s.p%100<=12 AND s.k IN ('B','H')")?;
        let changes = if overlap.is_empty() {
            vec![]
        } else {
            // 原表与新表按业务内容分组，保留真实重复行的出现次数，避免两张大表逐行互找。
            let identity="json_array(day,word,no,v,code,name,memo,dr,cr,opening,closing,dims,qty,unit,price,fx,ref,cover,firstp,included)";
            sets(&tx,&format!("WITH versions AS (
                SELECT k,rawp,firstp,{identity} AS value,1 AS n FROM entries WHERE id NOT IN (SELECT id FROM retained) AND (k,rawp,firstp) IN (SELECT k,rawp,firstp FROM scope)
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
        let (blank_amounts,missing_numbers):(i64,i64) = tx.query_row("SELECT count(*) FILTER (WHERE dr IS NULL AND cr IS NULL),count(*) FILTER(WHERE no='') FROM stage WHERE k IN ('J','A')",[],|r| Ok((r.get(0)?,r.get(1)?)))?;
        self.mapping = 导入映射::review(&tx).unwrap_or_default();
        let account_names = db::query::account_names(&tx, true)?;
        let direct = known
            && !self.org.is_empty()
            && !self.book.is_empty()
            && overlap.is_empty()
            && cumulative.is_empty()
            && protected.is_empty()
            && duplicates.is_empty()
            && uncertain == 0
            && missing_numbers == 0;
        tx.commit()?;
        self.summary = json!({"modes":modes,"org":self.org,"book":self.book,"overlap":overlap,"changes":changes,"cumulative":cumulative,"totals":totals,"checks":issues,"failed":failed,"excluded":excluded,"direct":direct,"uncertain":uncertain});
        self.summary["protected"] = json!(protected);
        self.summary["voidUpdates"] = json!(void_updates);
        self.summary["duplicates"] = json!(duplicates);
        self.summary["blankAmounts"] = json!(blank_amounts);
        self.summary["missingNumbers"] = json!(missing_numbers);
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
 DELETE FROM stage AS s WHERE NOT EXISTS(SELECT 1 FROM scope a WHERE a.k=s.k AND a.rawp=s.rawp AND a.firstp=s.firstp);
 DELETE FROM excluded WHERE (src,v) IN (SELECT src,v FROM withdrawn);")?;
        }
        let mut affected = BTreeSet::new();
        if mode == "补新" {
            for row in sets(tx, "SELECT DISTINCT p FROM withdrawn WHERE matched")? {
                affected.insert(row[0].parse()?);
            }
        }
        if mode == "更新" {
            for row in sets(tx, "SELECT DISTINCT p FROM excluded")? {
                affected.insert(row[0].parse()?);
            }
            // 全部来源均待选定时也允许归档原件，不改任何业务期间。
            if affected.is_empty()
                && tx.query_row("SELECT NOT EXISTS(SELECT 1 FROM scope)", [], |r| {
                    r.get::<_, bool>(0)
                })?
            {
                affected.insert(0);
            }
        }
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
        // 重导分录只更新凭证事实，不改原表的覆盖范围或时点金额。
        tx.execute_batch("DELETE FROM issues WHERE item='状态排除' AND rawp IN (SELECT rawp FROM scope WHERE k IN ('J','A'));
 INSERT INTO issues(p,item,result,code,v,src,line,rawp,status,group_key,raw_period) SELECT p,'状态排除',reason,'',v,src,line,rawp,'说明',json_array(rawp,v),rawp FROM excluded;
 DELETE FROM entries WHERE id NOT IN (SELECT id FROM retained) AND (k,rawp,firstp) IN (SELECT k,rawp,firstp FROM scope);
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

        audit::refresh_optional(tx, &affected)?;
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
            .zip(&self.cards)
            .filter(|(_, card)| !card.kind.is_empty() && card.error.is_empty())
            .filter_map(|(s, _)| s.handoff.as_ref())
            .map(|h| &h.meta["公司编码"])
            .find(|v| !v.is_empty())
        {
            parse::single(&mut db::setting(&tx, "公司编码")?, code)?;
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
            if !card.error.is_empty() {
                continue;
            }
            tx.execute(
                "INSERT OR REPLACE INTO templates VALUES(?,?)",
                params![card.sig, mapping::template(card)?],
            )?;
        }
        let actual = Self::apply(&tx, mode, affected, rules)?;
        let expected = &self.summary["modes"][mode];
        ensure!(
            expected["amounts"] == actual["amounts"] && expected["saved"] == actual["saved"],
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
        // 账龄结果每个账套只保存一份：任何成功导入都在通用清理前整类清除。
        // 清理异常单独随导入成功结果告警，不拦截原有导入成功；残留的旧结果因
        // 历史编号不再匹配而拒绝读取，下一次可写机会继续清理。
        if let Err(e) = db::saved::aging_clear_on_import(&tx) {
            result["agingWarning"] = json!(format!(
                "导入已成功，但账龄旧结果清理异常，旧结果已不可读，请稍后重新计算：{e:#}"
            ));
        }
        // 缓存失效处理失败时，旧结果的历史编号会自然过期，不能拦截导账。
        let _ = db::saved::imported(&tx, &self.summary["changes"]);
        tx.execute(
            "INSERT INTO history(summary) VALUES(?)",
            [result.to_string()],
        )?;
        clear(&tx)?;
        tx.commit()?;
        Ok(result)
    }
}
