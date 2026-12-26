mod selection;
pub use selection::{Rect, Stats};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Deserialize, Default)]
pub struct Query {
    pub size: u32,
    pub year: u16,
    pub from: u8,
    pub to: u8,
    pub include: String,
    pub exclude: String,
    pub prefix: String,
    pub sort: Vec<(usize, bool)>,
}

pub const ACCOUNTS: [(&str, &str); 8] = [
    ("01020101", "银行存款 / 工行 / 基本户"),
    ("01020102", "银行存款 / 工行 / 一般户"),
    ("11220101", "应收账款 / 国内 / 华东"),
    ("11220102", "应收账款 / 国内 / 华南"),
    ("60010101", "主营业务收入 / 产品 / 设备"),
    ("60010102", "主营业务收入 / 产品 / 配件"),
    ("66020101", "管理费用 / 日常 / 办公费"),
    ("66020102", "管理费用 / 日常 / 差旅费"),
];
const TYPES: [(&str, usize, usize); 8] = [
    ("销售设备确认收入", 2, 4),
    ("收到销售回款", 0, 2),
    ("支付办公用品采购款", 6, 0),
    ("销售配件确认收入", 3, 5),
    ("报销差旅费用", 7, 1),
    ("收到配件销售回款", 1, 3),
    ("销售设备现款入账", 0, 4),
    ("销售配件现款入账", 1, 5),
];
const CLIENTS: [&str; 5] = ["远航机械", "明川商贸", "海岳实业", "新禾科技", "恒信制造"];
const DEPTS: [&str; 3] = ["销售一部", "华南分部", "综合管理部"];

/// 金额用整数分。重复文本只保留字典索引，一张凭证相邻两行借贷配平。
pub struct Entry {
    day: u16,
    kind: u8,
    account: u8,
    client: u8,
    dept: u8,
    debit: bool,
    cents: u32,
}
impl Entry {
    fn month(&self) -> u8 {
        (self.day / 28 + 1) as u8
    }
    fn code(&self) -> &'static str {
        ACCOUNTS[self.account as usize].0
    }
    fn summary(&self) -> &'static str {
        TYPES[self.kind as usize].0
    }
    fn amount(&self, c: usize) -> Option<i64> {
        (c == if self.debit { 6 } else { 7 }).then_some(self.cents as i64)
    }
    fn compare(&self, b: &Self, col: usize) -> std::cmp::Ordering {
        match col {
            0 => self.day.cmp(&b.day),
            1 => self.month().cmp(&b.month()),
            3 => self.summary().cmp(b.summary()),
            4 => self.code().cmp(b.code()),
            5 => ACCOUNTS[self.account as usize]
                .1
                .cmp(ACCOUNTS[b.account as usize].1),
            6 | 7 => self.amount(col).cmp(&b.amount(col)),
            8 => CLIENTS[self.client as usize].cmp(CLIENTS[b.client as usize]),
            9 => DEPTS[self.dept as usize].cmp(DEPTS[b.dept as usize]),
            _ => std::cmp::Ordering::Equal,
        }
    }
    fn cell(&self, id: u32, year: u16, col: usize) -> String {
        match col {
            0 => format!("{year}-{:02}-{:02}", self.month(), self.day % 28 + 1),
            1 => format!("{:02}期", self.month()),
            2 => format!("记-{:07}", id / 2 + 1),
            3 => self.summary().into(),
            4 => self.code().into(),
            5 => ACCOUNTS[self.account as usize].1.into(),
            6 | 7 => self
                .amount(col)
                .map(|n| format!("{}.{:02}", n / 100, n % 100))
                .unwrap_or_default(),
            8 => CLIENTS[self.client as usize].into(),
            9 => DEPTS[self.dept as usize].into(),
            _ => unreachable!(),
        }
    }
}
pub fn generate(size: u32, year: u16) -> Result<Arc<Vec<Entry>>, String> {
    if !matches!(size, 50_000 | 500_000 | 2_500_000) || !matches!(year, 2024..=2026) {
        return Err("模拟规模或年度无效".into());
    }
    let mut rows = Vec::with_capacity(size as usize);
    let mut seed = year as u32;
    for i in 0..size / 2 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let kind = (i % 8) as u8;
        let (_, dr, cr) = TYPES[kind as usize];
        for (debit, account) in [(true, dr), (false, cr)] {
            rows.push(Entry {
                day: (i * 672 / size) as u16,
                kind,
                account: account as u8,
                client: (i % 5) as u8,
                dept: (i % 3) as u8,
                debit,
                cents: 1000 + seed % if dr >= 6 { 120000 } else { 3000000 },
            });
        }
    }
    Ok(Arc::new(rows))
}

#[derive(Serialize, Default, Clone)]
pub struct Summary {
    pub count: usize,
    pub debit: i64,
    pub credit: i64,
    pub accounts: Vec<(&'static str, &'static str, i64, i64)>,
    pub income: [i64; 12],
}
pub struct View {
    pub rows: Arc<Vec<Entry>>,
    pub year: u16,
    ids: Vec<u32>,
}
impl View {
    pub fn select(rows: Arc<Vec<Entry>>, q: &Query) -> Result<Self, String> {
        if !(1..=12).contains(&q.from)
            || !(q.from..=12).contains(&q.to)
            || q.sort.len() > 10
            || q.sort.iter().any(|s| s.0 >= 10)
        {
            return Err("期间或排序列无效".into());
        }
        let kinds = TYPES.map(|(s, _, _)| {
            s.contains(&q.include) && (q.exclude.is_empty() || !s.contains(&q.exclude))
        });
        let codes = ACCOUNTS.map(|(s, _)| s.starts_with(&q.prefix));
        let mut ids = Vec::with_capacity(rows.len());
        for (i, r) in rows.iter().enumerate() {
            if (q.from..=q.to).contains(&r.month())
                && kinds[r.kind as usize]
                && codes[r.account as usize]
            {
                ids.push(i as u32)
            }
        }
        if !q.sort.is_empty() {
            ids.sort_unstable_by(|&a, &b| {
                for &(col, desc) in &q.sort {
                    let cmp = if col == 2 {
                        (a / 2).cmp(&(b / 2))
                    } else {
                        rows[a as usize].compare(&rows[b as usize], col)
                    };
                    if !cmp.is_eq() {
                        return if desc { cmp.reverse() } else { cmp };
                    }
                }
                a.cmp(&b)
            });
        }
        Ok(Self {
            rows,
            year: q.year,
            ids,
        })
    }
    pub fn summary(&self) -> Summary {
        let mut t = Summary {
            count: self.ids.len(),
            accounts: ACCOUNTS.map(|(c, n)| (c, n, 0, 0)).into(),
            ..Default::default()
        };
        for &id in &self.ids {
            let r = &self.rows[id as usize];
            let n = r.cents as i64;
            let a = &mut t.accounts[r.account as usize];
            if r.debit {
                a.2 += n;
                t.debit += n
            } else {
                a.3 += n;
                t.credit += n
            }
            if matches!(r.account, 4 | 5) {
                t.income[r.month() as usize - 1] += n
            }
        }
        t
    }
    pub fn page(&self, start: usize, limit: usize) -> Result<Vec<[String; 10]>, String> {
        if start > self.ids.len() || limit > 2048 {
            return Err("读取范围无效".into());
        }
        Ok(self.ids[start..]
            .iter()
            .take(limit)
            .map(|&id| {
                let row = &self.rows[id as usize];
                std::array::from_fn(|c| row.cell(id, self.year, c))
            })
            .collect())
    }
}
#[cfg(test)]
mod tests;
