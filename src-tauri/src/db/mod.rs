use rusqlite::Connection;
use std::path::Path;
pub mod audit;
pub mod balance;
pub mod query;
pub mod resources;
use anyhow::{ensure, Result as Checked};
use rusqlite::OptionalExtension;

pub fn setting(c: &Connection, key: &str) -> Checked<String> {
    Ok(
        c.query_row("SELECT value FROM config WHERE key=?", [key], |r| r.get(0))
            .optional()?
            .unwrap_or_default(),
    )
}
pub fn put(c: &Connection, key: &str, value: &str) -> Checked<()> {
    c.execute("INSERT OR REPLACE INTO config VALUES(?,?)", [key, value])?;
    Ok(())
}
pub fn pack(c: &Connection, path: &Path) -> Checked<()> {
    ensure!(
        path.extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("auditbook"))
            && !path.exists(),
        "请选择未使用的 .auditbook 文件名"
    );
    c.execute("VACUUM INTO ?", [path.to_str().unwrap_or_default()])?;
    let copy = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    ensure!(
        copy.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))? == "ok",
        "副本校验未通过"
    );
    Ok(())
}

/// 一个文件对应一个单体账套。版本记录和建表在同一事务提交。
pub fn open(path: &Path) -> Result<Connection, String> {
    if !path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("auditbook"))
    {
        return Err("请选择 .auditbook 账套文件".into());
    }
    let existing = path.exists();
    let mut upgrade = false;
    if existing {
        let check = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| e.to_string())?;
        let version = check.query_row("SELECT version FROM schema_version WHERE id=1", [], |r| {
            r.get::<_, i64>(0)
        });
        // WAL 会持久改写文件头，先拒绝不支持的版本。
        if !matches!(version, Ok(1..=7)) {
            return Err("无法识别账套版本，请核对文件".into());
        }
        upgrade = version.unwrap() < 7;
    }
    let mut db = Connection::open(path).map_err(|e| e.to_string())?;
    if upgrade {
        backup(&db, path).map_err(|e| format!("升级前备份失败，已停止升级。{e}"))?;
    }
    resources::tune(&db, 1).map_err(|e| e.to_string())?;
    let mode: String = db
        .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
        .map_err(|e| e.to_string())?;
    if mode != "wal" {
        return Err("账套未能启用 WAL".into());
    }
    if !existing || upgrade {
        migrate(&mut db, upgrade).map_err(|e| format!("账套初始化失败，请检查文件及版本。{e}"))?;
    }
    Ok(db)
}

fn backup(db: &Connection, path: &Path) -> Checked<()> {
    #[cfg(test)]
    let dir = std::env::temp_dir().join("超级小账套升级备份");
    #[cfg(not(test))]
    let dir = std::path::PathBuf::from(
        std::env::var_os("USERPROFILE").ok_or_else(|| anyhow::anyhow!("未找到用户目录"))?,
    )
    .join("BackUp")
    .join("超级小账套升级备份");
    std::fs::create_dir_all(&dir)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    pack(db, &dir.join(format!("{stem}_{stamp}.auditbook")))
}

fn migrate(db: &mut Connection, upgrade: bool) -> Checked<()> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_version (
        id INTEGER PRIMARY KEY CHECK(id=1), version INTEGER NOT NULL);
        INSERT OR IGNORE INTO schema_version VALUES (1,1);",
    )?;
    let version: i64 = tx.query_row("SELECT version FROM schema_version WHERE id=1", [], |r| {
        r.get(0)
    })?;
    if version == 1 {
        tx.execute_batch(include_str!("schema.sql"))?;
    }
    if version == 1 || version == 2 {
        tx.execute_batch(include_str!("flows.sql"))?;
    } else if !matches!(version, 3..=6) {
        anyhow::bail!("不支持的账套版本");
    }
    if version < 4 {
        tx.execute_batch(include_str!("原始期间.sql"))?;
    }
    if version < 5 {
        tx.execute_batch(
            "ALTER TABLE marks ADD COLUMN tag TEXT NOT NULL DEFAULT '';
            ALTER TABLE marks ADD COLUMN note TEXT NOT NULL DEFAULT '';
            UPDATE schema_version SET version=5;",
        )?;
    }
    if version < 6 {
        tx.execute_batch(
            "ALTER TABLE issues ADD COLUMN evidence TEXT;
            ALTER TABLE pending ADD COLUMN tag TEXT NOT NULL DEFAULT '';
            ALTER TABLE pending ADD COLUMN note TEXT NOT NULL DEFAULT '';
            ALTER TABLE pending ADD COLUMN original_key TEXT NOT NULL DEFAULT '';
            UPDATE schema_version SET version=6;",
        )?;
    }
    tx.execute_batch(crate::closing::SCHEMA)?;
    tx.execute_batch("INSERT OR IGNORE INTO config VALUES('按层级核对结转及本年利润明细','1');")?;
    for (col, ty) in [
        ("status", "TEXT"),
        ("group_key", "TEXT"),
        ("row_count", "INTEGER DEFAULT 1"),
        ("raw_period", "TEXT"),
        ("dr_delta", "INTEGER"),
        ("cr_delta", "INTEGER"),
    ] {
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('issues') WHERE name=?)",
            [col],
            |r| r.get::<_, bool>(0),
        )? {
            tx.execute_batch(&format!("ALTER TABLE issues ADD COLUMN {col} {ty}"))?;
        }
    }
    if upgrade {
        upgrade_data(&tx)?;
    }
    tx.execute_batch("UPDATE schema_version SET version=7 WHERE id=1")?;
    tx.commit()?;
    Ok(())
}

fn upgrade_data(c: &Connection) -> Checked<()> {
    use crate::importer;
    use audit::sets;
    // 留存逐行快照，包含空值、覆盖标志、金额与所有来源键。只比较允许改变的五列之外的内容。
    c.execute_batch("CREATE TEMP TABLE original AS SELECT * FROM entries;
    CREATE UNIQUE INDEX temp.old_id ON original(id);
    CREATE INDEX temp.old_source ON original(src,line);
    CREATE TEMP TABLE stage AS SELECT * FROM entries WHERE 0;
    CREATE TEMP TABLE excluded(v TEXT PRIMARY KEY,reason TEXT,src INTEGER,line INTEGER,p INTEGER,rawp TEXT);
    CREATE INDEX temp.probe ON stage(line,firstp);
    CREATE TEMP TABLE clean(id INTEGER PRIMARY KEY,dims TEXT);
    CREATE TEMP TABLE old_marks AS SELECT * FROM marks;
    CREATE TEMP TABLE old_pending AS SELECT rowid,* FROM pending;
    CREATE TEMP TABLE old_closing AS SELECT * FROM closing WHERE manual=1;
    CREATE TEMP TABLE old_pairs AS SELECT rowid,* FROM allocation WHERE manual=1;
    DELETE FROM issues WHERE item!='状态排除';
    UPDATE issues SET status='说明',raw_period=rawp,group_key=json_array(item,rawp,v) WHERE item='状态排除';")?;
    for r in sets(c, "SELECT kind,key,summary FROM marks")? {
        if audit::signature(c, &r[0], &r[1])?.as_ref() != Some(&r[2]) {
            c.execute("INSERT INTO issues(p,rawp,item,status,result,group_key,evidence) VALUES(0,'','勾选升级','待核实','历史签名与来源不一致，保留原记录',json_array('勾选升级',?,?),json_object('key',?))",[&r[0],&r[1],&r[1]])?;
            c.execute(
                "UPDATE old_marks SET summary=NULL WHERE kind=? AND key=?",
                [&r[0], &r[1]],
            )?;
        }
    }
    for r in sets(c, "SELECT DISTINCT src FROM original WHERE src IS NOT NULL")? {
        let src = r[0].parse::<i64>()?;
        c.execute_batch("DELETE FROM stage;DELETE FROM excluded;")?;
        let Ok((s, mut card)) = importer::raw(c, src) else {
            continue;
        };
        importer::mapping::paired_headers(&mut card);
        if importer::parse::stage(
            c,
            &s,
            &card,
            src,
            &mut String::new(),
            &mut String::new(),
            None,
        )
        .is_err()
        {
            continue;
        }
        c.execute("INSERT INTO clean SELECT e.id,min(s.dims) FROM original e JOIN stage s ON s.line=e.line AND s.firstp=e.firstp
            AND s.rawp=e.rawp AND s.k=e.k AND s.code=e.code AND s.name IS e.name AND s.day IS e.day AND s.v IS e.v
            AND s.memo IS e.memo AND s.dr IS e.dr AND s.cr IS e.cr AND s.opening IS e.opening AND s.closing IS e.closing
            AND s.ref IS e.ref WHERE e.src=? AND s.dims NOT LIKE '%未拆分:%' AND s.dims NOT LIKE '%原文%'
            AND NOT EXISTS(SELECT 1 FROM original x WHERE x.src=e.src AND x.line=e.line AND x.firstp=e.firstp AND x.id!=e.id)
            GROUP BY e.id HAVING count(*)=1",[src])?;
    }
    // 回退一组后可能与另一组原键冲突，直到没有新的碰撞。
    loop {
        if c.execute("DELETE FROM clean WHERE id IN (SELECT e.id FROM original e JOIN clean x ON x.id=e.id
         JOIN (SELECT rawp,firstp,code,coalesce(c.dims,o.dims) d FROM original o LEFT JOIN clean c USING(id)
         WHERE k='H' GROUP BY rawp,firstp,code,d HAVING count(*)>1) bad USING(rawp,firstp,code)
         WHERE e.k='H' AND x.dims=bad.d)",[])?==0 {break}
    }
    c.execute_batch("INSERT INTO issues(p,rawp,raw_period,item,status,result,code,v,src,line,group_key,evidence)
        SELECT p,rawp,rawp,'升级核验','待核实','原表或映射缺失、原行不唯一、辅助冲突或余额键冲突，保留原值',code,v,src,line,
        json_array('升级核验',src,code,dims),json_object('id',id,'batch',src,'line',line) FROM original WHERE id NOT IN(SELECT id FROM clean);
        UPDATE entries SET dims=(SELECT dims FROM clean WHERE id=entries.id) WHERE id IN(SELECT id FROM clean);
        DROP TABLE stage; DROP TABLE excluded;")?;
    for r in sets(
        c,
        "SELECT key,substr(key,6),value FROM config WHERE key LIKE 'rule:%' AND value!=''",
    )? {
        let ok=c.query_row("SELECT EXISTS(SELECT 1 FROM entries WHERE code=? AND instr('；'||dims,'；'||?||':')>0)",[&r[1],&r[2]],|x|x.get::<_,bool>(0))?;
        if !ok {
            c.execute("INSERT INTO pending(kind,original_key,summary,reason) VALUES('主辅助规则',?,?,'原维度不再唯一有效')",[&r[0],&r[2]])?;
            put(c, &r[0], "")?;
        }
    }
    crate::analysis::check_aliases(c)?;
    importer::dimensions(c, "entries")?;
    let periods = sets(c, "SELECT DISTINCT p FROM entries")?
        .into_iter()
        .map(|r| r[0].parse())
        .collect::<Result<_, _>>()?;
    audit::link(c, &periods, true)?;
    ensure!(sets(c,"SELECT j.id FROM entries j JOIN relink USING(id) WHERE j.k='J' AND j.extra IS NOT coalesce(
        (SELECT group_concat(a.dims,'；' ORDER BY a.id) FROM entries a WHERE a.k='A' AND a.link=j.id),'') LIMIT 1")?.is_empty(),"主账附加信息与辅助关联不一致");
    c.execute_batch("DROP TABLE relink")?;
    crate::closing::scan(c, "1")?;
    crate::reclass::upgrade(c)?;
    for r in sets(
        c,
        "SELECT kind,key FROM old_marks WHERE summary IS NOT NULL",
    )? {
        let sig =
            audit::signature(c, &r[0], &r[1])?.ok_or_else(|| anyhow::anyhow!("勾选来源缺失"))?;
        c.execute(
            "UPDATE marks SET summary=? WHERE kind=? AND key=?",
            [&sig, &r[0], &r[1]],
        )?;
        ensure!(
            audit::signature(c, &r[0], &r[1])?
                == c.query_row(
                    "SELECT summary FROM marks WHERE kind=? AND key=?",
                    [&r[0], &r[1]],
                    |x| x.get(0)
                )?,
            "勾选签名未通过"
        );
    }
    audit::refresh(c, &periods)?;
    let fields="id,k,p,firstp,cover,day,word,no,v,code,name,memo,dr,cr,opening,closing,qty,unit,price,fx,enabled,src,line,ref,rawp,included";
    for (old, new) in [
        (
            format!("SELECT {fields} FROM original"),
            format!("SELECT {fields} FROM entries"),
        ),
        (
            "SELECT kind,key,tag,note FROM old_marks".into(),
            "SELECT kind,key,tag,note FROM marks".into(),
        ),
        (
            "SELECT * FROM old_closing".into(),
            "SELECT * FROM closing WHERE manual=1".into(),
        ),
        (
            "SELECT * FROM old_pairs".into(),
            "SELECT rowid,* FROM allocation WHERE manual=1".into(),
        ),
    ] {
        ensure!(
            sets(c, &format!("{old} EXCEPT {new} LIMIT 1"))?.is_empty()
                && sets(c, &format!("{new} EXCEPT {old} LIMIT 1"))?.is_empty(),
            "升级前后业务数据或人工成果不一致"
        );
    }
    ensure!(
        sets(
            c,
            "SELECT * FROM old_pending EXCEPT SELECT rowid,* FROM pending LIMIT 1"
        )?
        .is_empty(),
        "原挂起记录已改变"
    );
    ensure!(sets(c,"SELECT 1 FROM clean x JOIN entries e USING(id) LEFT JOIN entries j ON j.id=e.link
        WHERE x.dims IS NOT e.dims OR e.k='A' AND e.link IS NOT NULL AND (j.k IS NOT 'J' OR j.v IS NOT e.v OR j.code IS NOT e.code) LIMIT 1")?.is_empty(),"辅助关联不一致");
    c.execute_batch("DROP TABLE original;DROP TABLE clean;DROP TABLE old_marks;DROP TABLE old_pending;DROP TABLE old_closing;DROP TABLE old_pairs;")?;
    Ok(())
}

#[test]
fn reopen_and_rollback() {
    let file = std::path::PathBuf::from(format!(
        "target/账套测试-{}-{}.auditbook",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let mut db = open(&file).unwrap();
    {
        let tx = db.transaction().unwrap();
        tx.execute("UPDATE schema_version SET version=9", [])
            .unwrap();
    }
    drop(db);
    let db = open(&file).unwrap();
    let version: i64 = db
        .query_row("SELECT version FROM schema_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 7);
    assert!(open(Path::new("错误.xlsx")).is_err());
}
