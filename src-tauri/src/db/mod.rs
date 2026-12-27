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
    let mut db = Connection::open(path).map_err(|e| e.to_string())?;
    if existing {
        let version = db.query_row("SELECT version FROM schema_version WHERE id=1", [], |r| {
            r.get::<_, i64>(0)
        });
        // WAL 会持久改写文件头，先拒绝不支持的版本。
        if !matches!(version, Ok(1..=6)) {
            return Err("无法识别账套版本，请核对文件".into());
        }
    }
    resources::tune(&db, 1).map_err(|e| e.to_string())?;
    let mode: String = db
        .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
        .map_err(|e| e.to_string())?;
    if mode != "wal" {
        return Err("账套未能启用 WAL".into());
    }
    migrate(&mut db).map_err(|e| format!("账套初始化失败，请检查文件及版本。{e}"))?;
    Ok(db)
}

fn migrate(db: &mut Connection) -> rusqlite::Result<()> {
    let tx = db.transaction()?;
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
        return Err(rusqlite::Error::InvalidQuery);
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
        audit::rebuild_evidence(&tx)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(e.into()))?;
    }
    tx.execute_batch(crate::closing::SCHEMA)?;
    // 旧版账套首次打开时更新自动结转，失败则和标记一起回滚。
    if tx.execute(
        "INSERT OR IGNORE INTO config(key,value) VALUES('按层级核对结转及本年利润明细','1')",
        [],
    )? != 0
        && version >= 2
    {
        crate::closing::scan(&tx, "1")
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(e.into()))?;
    }
    tx.commit()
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
    assert_eq!(version, 6);
    assert!(open(Path::new("错误.xlsx")).is_err());
}
