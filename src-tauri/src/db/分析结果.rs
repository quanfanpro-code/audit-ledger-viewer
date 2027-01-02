use super::audit::sets;
use anyhow::{ensure, Result};
use flate2::{read::ZlibDecoder, write::ZlibEncoder, Compression};
use rusqlite::{params, Connection};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    hash::{Hash, Hasher},
    io::Read,
};

// 只在首次使用时创建，旧账套沿用原表结构。缓存内容不参与任何原账查询。
const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS analysis_results(
 kind TEXT, request TEXT, until INTEGER, history INTEGER, basis TEXT, data BLOB,
 PRIMARY KEY(kind,request))";
pub const NOTICE: &str = "本次分析结果未保存，仍可查看。";
fn digest(x: impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    x.hash(&mut h);
    h.finish()
}
pub fn basis(c: &Connection, financial: bool, aux: bool) -> Result<String> {
    let mut fields = sets(
        c,
        "SELECT key,value FROM config WHERE key='无余额表按零推算' ORDER BY key",
    )?;
    if aux || financial {
        fields.extend(sets(
            c,
            "SELECT key,value FROM config WHERE key LIKE 'rule:%' OR key='账簿' ORDER BY key",
        )?);
    }
    if financial {
        fields.extend(sets(c,"SELECT key,value FROM config WHERE key='财务分析' OR key LIKE '制度:%' OR key LIKE '表样:%' OR key LIKE '沿用:%' ORDER BY key")?);
        fields.extend(sets(
            c,
            "SELECT yr,version,point,code,object,data FROM adjustments ORDER BY 1,2,3,4,5",
        )?);
        fields.extend(sets(c,"SELECT e.rawp,e.v,e.code,e.line,z.amt,z.why FROM closing z JOIN entries e USING(id) WHERE z.manual=1 ORDER BY 1,2,3,4,5,6")?);
    }
    Ok(format!("1:{}", digest(fields)))
}

pub fn finance_horizon(a: &Value) -> i64 {
    let from = a["from"].as_i64().unwrap_or(0);
    let to = a["to"].as_i64().unwrap_or(0);
    if matches!(
        a["mode"].as_str().unwrap_or(""),
        "" | "多年度比较" | "同比分析" | "分月分季度"
    ) || from / 100 != to / 100
        || to == 0
    {
        return match a["last"].as_i64() {
            Some(y @ 1..=9998) => y * 100 + 12,
            _ => 999999,
        };
    }
    0
}

// 只有往来集中度及含它的整套导出会从拆分结果取得客户归属。
// 后台自动拆分可在另一个连接提交，内存和账套均按实际拆分内容区分。
pub fn finance_basis(c: &Connection, a: &Value) -> Result<String> {
    let mut key = basis(c, true, true)?;
    // 旧版动态结果只登记到当时最后一期，补导后可能仍被保留。
    if finance_horizon(a) == 999999 {
        key.push_str(":动态年度");
    }
    if a["kind"] == 7 || a["batch"] == true {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let mut stmt = c.prepare(
            "SELECT i,j,a,b FROM allocation WHERE i!=j AND why NOT LIKE '%待核%' ORDER BY rowid",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            for index in 0..4 {
                row.get::<_, i64>(index)?.hash(&mut h);
            }
        }
        key.push_str(&format!(":{}", h.finish()));
    }
    Ok(key)
}
pub fn read<T: DeserializeOwned>(c: &Connection, kind: &str, key: &str, basis: &str) -> Option<T> {
    let data:Vec<u8>=c.query_row("SELECT data FROM analysis_results WHERE kind=? AND request=? AND basis=? AND history=(SELECT coalesce(max(id),0) FROM history)",
        params![kind,key,basis],|r|r.get(0)).ok()?;
    let mut raw = Vec::new();
    ZlibDecoder::new(data.as_slice())
        .take(256 << 20)
        .read_to_end(&mut raw)
        .ok()?;
    serde_json::from_slice(&raw).ok()
}
pub fn write(
    c: &Connection,
    kind: &str,
    key: &str,
    basis: &str,
    until: i64,
    x: &impl Serialize,
) -> Result<()> {
    let mut zip = ZlibEncoder::new(Vec::new(), Compression::fast());
    serde_json::to_writer(&mut zip, x)?;
    let data = zip.finish()?;
    c.execute_batch(SCHEMA)?;
    c.execute("INSERT OR REPLACE INTO analysis_results VALUES(?,?,?,(SELECT coalesce(max(id),0) FROM history),?,?)",
        params![kind,key,until,basis,data])?;
    Ok(())
}

// 账龄独占 kind='账龄'，每个账套只保存当前有效的一份结果。
// 导账成功或影响分户身份的设置变更后在同一事务内整类清除；
// 表不存在或从未保存过账龄结果时静默返回，不建表、不扫描其他分析结果。
pub fn aging_clear(c: &Connection) -> Result<()> {
    if !c.table_exists(None, "analysis_results")? {
        return Ok(());
    }
    c.execute("DELETE FROM analysis_results WHERE kind='账龄'", [])?;
    Ok(())
}

// 当前账套是否存在账龄结果（含清理失败后的残留）。不建表。
pub fn aging_present(c: &Connection) -> Result<bool> {
    if !c.table_exists(None, "analysis_results")? {
        return Ok(false);
    }
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM analysis_results WHERE kind='账龄')",
        [],
        |r| r.get::<_, bool>(0),
    )?)
}

// 在已有事务内隔离清理：用保存点隔离异常，失败不回滚原保存、不污染外层事务，
// 由调用方随成功结果单独报告；残留行因历史编号或依据不符始终不可读，下一可写机会再清。
pub fn aging_clear_isolated(c: &Connection) -> Result<()> {
    if !aging_present(c)? {
        return Ok(());
    }
    c.execute_batch("SAVEPOINT aging_clear_isolated")?;
    match aging_clear(c) {
        Ok(()) => {
            c.execute_batch("RELEASE aging_clear_isolated")?;
            Ok(())
        }
        Err(e) => {
            let _ = c.execute_batch("ROLLBACK TO aging_clear_isolated;RELEASE aging_clear_isolated");
            Err(e)
        }
    }
}

// 导入提交点的账龄清理：未用过账龄时不建表、不扫账，直接走原路径。
pub fn aging_clear_on_import(c: &Connection) -> Result<()> {
    aging_clear_isolated(c)
}

// 与导入共用同一个事务。上月、上年同期和以前期间的余额都可能影响以后的月份。
// 账龄单独清理：通用历史续号不能把残留的旧账龄结果变成“当前有效”。
pub fn imported(c: &Connection, changes: &Value) -> Result<()> {
    if !c.table_exists(None, "analysis_results")? {
        return Ok(());
    }
    let history: i64 = c.query_row("SELECT coalesce(max(id),0) FROM history", [], |r| r.get(0))?;
    c.execute(
        "DELETE FROM analysis_results WHERE history<>? AND kind<>'账龄'",
        [history],
    )?;
    let scope = sets(c, "SELECT k,rawp,firstp,p FROM scope")?;
    for row in scope {
        if changes.as_array().into_iter().flatten().any(|x| {
            x[0] == row[0] && x[1] == row[1] && x[4] == row[2] && x[2] == "0" && x[3] == "0"
        }) {
            continue;
        }
        let p = row[3].parse::<i64>()?;
        let first = row[2].parse::<i64>().unwrap_or(p);
        let affected = if first > 0 { first.min(p) } else { p };
        let affected = affected.min(affected / 100 * 100 + 12);
        c.execute(
            "DELETE FROM analysis_results WHERE kind<>'账龄' AND (
            (kind='班福' AND ?1='J' AND until=?2)
            OR (kind<>'班福' AND until>=?3 AND (kind<>'月度' OR ?1 IN ('B','J'))))",
            params![row[0], p, affected],
        )?;
    }
    c.execute(
        "UPDATE analysis_results SET history=? WHERE kind<>'账龄'",
        [history + 1],
    )?;
    Ok(())
}

pub fn digit(dr: Option<i64>, cr: Option<i64>) -> u8 {
    let mut n = dr.unwrap_or_default().unsigned_abs() as u128
        + cr.unwrap_or_default().unsigned_abs() as u128;
    while n >= 10 {
        n /= 10;
    }
    n as u8
}
pub fn benford(c: &Connection) -> Result<Value> {
    type Counts = BTreeMap<String, [u64; 9]>;
    let tx = c.unchecked_transaction().ok();
    let mut counts = BTreeMap::new();
    let mut built = 0;
    let mut notice = "";
    // 按期间索引跳到下一期，命中时不用再逐行读取序时账。
    let mut next = c.prepare("SELECT min(p) FROM entries WHERE k='J' AND p>?")?;
    let mut prev = i64::MIN;
    let mut rows = c.prepare("SELECT code,dr,cr FROM entries WHERE k='J' AND p=?")?;
    while let Some(p) = next.query_row([prev], |r| r.get::<_, Option<i64>>(0))? {
        ensure!(p > prev, "期间顺序有误");
        prev = p;
        let key = p.to_string();
        let data = if let Some(saved) = read::<Counts>(c, "班福", &key, "1") {
            saved
        } else {
            let mut data = Counts::new();
            let mut it = rows.query([p])?;
            while let Some(row) = it.next()? {
                let d = digit(row.get(1)?, row.get(2)?);
                if d > 0 {
                    let code = row.get_ref(0)?.as_str()?;
                    data.entry(code.to_owned()).or_default()[d as usize - 1] += 1;
                }
            }
            built += 1;
            if write(c, "班福", &key, "1", p, &data).is_err() {
                notice = NOTICE
            }
            data
        };
        counts.insert(key, data);
    }
    if tx.is_some_and(|t| t.commit().is_err()) {
        notice = NOTICE
    }
    let (names, parents) = super::balance::journal_names(c)?;
    Ok(
        json!({"counts":counts,"names":names,"parents":parents,"built":built,"saveNotice":notice}),
    )
}
