use anyhow::Result;
use rusqlite::{Connection, OpenFlags};
use std::thread;

#[derive(Debug, Clone, Copy)]
pub struct Budget {
    pub workers: usize,
    pub mib: usize,
    pub free: usize,
}
pub fn budget() -> Budget {
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(status: *mut u64) -> i32;
    }
    // MEMORYSTATUSEX 前 8 字节分别是结构长度和负载率，其后是总量和可用量。
    let mut status = [64u64, 0, 0, 0, 0, 0, 0, 0];
    let free = if unsafe { GlobalMemoryStatusEx(status.as_mut_ptr()) } != 0 {
        status[2] as usize / 1048576
    } else {
        512
    };
    #[cfg(test)]
    if std::env::var_os("LEDGER_LOW").is_some() {
        return Budget {
            workers: 1,
            mib: 16,
            free,
        };
    }
    let cpu = thread::available_parallelism().map_or(1, usize::from);
    Budget {
        workers: cpu.div_ceil(2).min((free / 512).max(1)),
        mib: (free / 24).max(8),
        free,
    }
}
pub fn tune(c: &Connection, readers: usize) -> rusqlite::Result<()> {
    use rusqlite::functions::FunctionFlags;
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    c.create_scalar_function("is_child_code", 2, flags, |ctx| {
        Ok(super::balance::is_child_code(
            ctx.get_raw(0).as_str().unwrap_or_default(),
            ctx.get_raw(1).as_str().unwrap_or_default(),
        ))
    })?;
    c.create_scalar_function("unparsed_dims", 1, flags, |ctx| {
        let raw = ctx.get_raw(0).as_str().unwrap_or_default();
        Ok(crate::importer::dims::parts(raw).any(|s| crate::importer::dims::unparsed(raw, s)))
    })?;
    let b = budget();
    let cache = (b.mib / readers).max(4) * 1024;
    let temp = if b.free >= 3072 && b.mib >= 96 {
        "MEMORY"
    } else {
        "FILE"
    };
    let mmap = if b.mib >= 96 {
        b.mib * 4 * 1048576 / readers
    } else {
        0
    };
    c.execute_batch(&format!("PRAGMA mmap_size={mmap};PRAGMA trusted_schema=OFF;PRAGMA temp_store={temp};PRAGMA cache_size=-{cache};PRAGMA threads={};",b.workers-1))
}
pub fn chunks<I: Sync, T: Send>(
    items: &[I],
    min: usize,
    f: impl Fn(&[I]) -> Result<T> + Sync,
) -> Result<Vec<T>> {
    let n = budget().workers.min(items.len() / min);
    if n <= 1 {
        return Ok(vec![f(items)?]);
    }
    thread::scope(|s| {
        let jobs = items
            .chunks(items.len().div_ceil(n))
            .map(|part| s.spawn(|| f(part)))
            .collect::<Vec<_>>();
        jobs.into_iter()
            .map(|job| job.join().map_err(|_| anyhow::anyhow!("并行计算中断"))?)
            .collect()
    })
}
// 多连接只读计算前后检查同一主连接的版本。已在快照内、无文件或有并发提交时沿用单连接。
pub fn parallel_read<I: Sync, T: Send>(
    c: &Connection,
    items: &[I],
    f: impl Fn(&mut Connection, &[I]) -> Result<T> + Sync,
) -> Result<Option<Vec<T>>> {
    let n = budget().workers.min(items.len());
    let Some(path) = c
        .path()
        .filter(|s| !s.is_empty() && n > 1 && c.is_autocommit())
    else {
        return Ok(None);
    };
    let version = || c.query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0));
    let before = version()?;
    let result = chunks(items, 1, |part| {
        let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        tune(&db, n)?;
        db.execute_batch("BEGIN")?;
        f(&mut db, part)
    })?;
    Ok((version()? == before).then_some(result))
}
