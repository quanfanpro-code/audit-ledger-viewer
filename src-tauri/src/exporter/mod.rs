use crate::db::query::{numeric, whole, Table, TableKind};
use anyhow::{ensure, Result};
use rusqlite::Connection;
use rust_xlsxwriter::{Format, Formula, Workbook};
use serde_json::{json, Value};
use std::{
    io::{self, Write},
    sync::{Arc, Mutex},
};

pub const CAP: usize = 1048574;
pub fn offer_csv(n: usize) -> bool {
    n > 500000
}
pub type Rect = [usize; 4];
pub struct Selection {
    pub table: Arc<Table>,
    bands: Vec<(usize, usize, Vec<usize>)>,
    pub cols: Vec<usize>,
    pub count: usize,
    pub net: bool,
}
impl Selection {
    pub fn new(c: &Connection, mut table: Arc<Table>, rects: &[Rect], mode: &str) -> Result<Self> {
        let mut count = table.len();
        ensure!(count > 0, "没有可输出的记录");
        ensure!(rects.len() <= 256, "选区过多");
        let mut bands = vec![];
        let all: Vec<usize> = (0..table.cols.len()).collect();
        let mut mask = std::collections::BTreeSet::new();
        if matches!(mode, "选区" | "所选分录" | "完整凭证") {
            ensure!(!rects.is_empty(), "请先选择分录或单元格");
            let mut edges = vec![];
            for &[a, b, x, y] in rects {
                ensure!(
                    a <= x && x < count && b <= y && y < table.cols.len(),
                    "选区越界"
                );
                edges.extend([a, x + 1]);
            }
            edges.sort();
            edges.dedup();
            count = 0;
            for pair in edges.windows(2) {
                let mut bits = Vec::new();
                for &[a, b, x, y] in rects {
                    if a <= pair[0] && pair[0] <= x {
                        bits.extend(b..=y)
                    }
                }
                if !bits.is_empty() {
                    bits.sort_unstable();
                    bits.dedup();
                    if mode != "选区" {
                        bits = all.clone()
                    }
                    mask.extend(bits.iter().copied());
                    bands.push((pair[0], pair[1], bits));
                    count += pair[1] - pair[0]
                }
            }
            if mode == "完整凭证" {
                ensure!(table.lines, "请从分录表选择凭证");
                table = Arc::new(whole(c, &table, bands.iter().flat_map(|&(a, b, _)| a..b))?);
                count = table.len();
                bands = vec![(0, count, all.clone())];
            }
        } else {
            bands.push((0, count, all.clone()));
            mask.extend(all);
        }
        let cols = mask.into_iter().collect();
        Ok(Self {
            table,
            bands,
            cols,
            count,
            net: false,
        })
    }
    fn sign(&self, r: &mut [String], bits: &[usize]) {
        if self.table.kind == TableKind::Other {
            return;
        }
        let keys = self.table.keys();
        for (amount, dir) in [("opening", "openDir"), ("closing", "dir")] {
            if let (Some(i), Some(j)) = (
                keys.iter().position(|x| x == amount),
                keys.iter().position(|x| x == dir),
            ) {
                if (self.net || !bits.contains(&j))
                    && r[j] == "贷"
                    && !r[i].is_empty()
                    && !r[i].starts_with('-')
                {
                    r[i].insert(0, '-');
                }
            }
        }
    }
    fn each(
        &self,
        c: &Connection,
        mut skip: usize,
        mut left: usize,
        mut visit: impl FnMut(Vec<String>) -> Result<()>,
    ) -> Result<()> {
        for &(a, b, ref bits) in &self.bands {
            if left == 0 {
                break;
            }
            if skip >= b - a {
                skip -= b - a;
                continue;
            }
            let start = a + skip;
            skip = 0;
            for p in (start..b.min(start + left)).step_by(2048) {
                for mut row in self.table.read(c, p, left.min(2048).min(b - p))? {
                    self.sign(&mut row, bits);
                    let data = self
                        .cols
                        .iter()
                        .map(|&i| {
                            if bits.binary_search(&i).is_ok() {
                                std::mem::take(&mut row[i])
                            } else {
                                String::new()
                            }
                        })
                        .collect();
                    visit(data)?;
                    left -= 1;
                }
            }
        }
        Ok(())
    }
    pub fn stats(&self, c: &Connection) -> Result<Value> {
        let mut n = 0;
        let mut nums = 0u64;
        let mut amount = 0i128;
        let mut amounts = 0u64;
        let (mut min, mut max) = (i64::MAX, i64::MIN);
        let mut other = 0.;
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        let mut unit = None;
        let mut mixed = false;
        let mut price = false;
        let mut cols = self.cols.clone();
        let unit_col = self.table.cols.iter().position(|s| s == "单位");
        if let Some(index) = unit_col
            .filter(|j| !cols.contains(j) && cols.iter().any(|&i| self.table.cols[i] == "数量"))
        {
            cols.push(index)
        }
        let mut scan = Selection {
            table: self.table.clone(),
            bands: self.bands.clone(),
            cols,
            count: self.count,
            net: self.net,
        };
        if let Some(index) = unit_col {
            for (_, _, bits) in &mut scan.bands {
                if let Err(i) = bits.binary_search(&index) {
                    bits.insert(i, index)
                }
            }
        }
        scan.each(c, 0, self.count, |r| {
            if let Some(i) = scan.cols.iter().position(|&j| Some(j) == unit_col) {
                if self
                    .cols
                    .iter()
                    .enumerate()
                    .any(|(k, &j)| self.table.cols[j] == "数量" && !r[k].is_empty())
                {
                    if r[i].is_empty() || unit.as_ref().is_some_and(|s| s != &r[i]) {
                        mixed = true
                    }
                    unit = Some(r[i].clone());
                }
            }
            for (i, v) in r.iter().take(self.cols.len()).enumerate() {
                if v.is_empty() {
                    continue;
                }
                n += 1;
                let label = &self.table.cols[self.cols[i]];

                if numeric(label) {
                    if let Ok(x) = v.parse::<f64>() {
                        nums += 1;
                        if matches!(label.as_str(), "数量" | "单价" | "科目级次") {
                            other += x;
                        } else {
                            let value = crate::importer::parse::amount(v)?.unwrap_or_default();
                            amount += i128::from(value);
                            amounts += 1;
                            min = min.min(value);
                            max = max.max(value);
                        }
                        lo = lo.min(x);
                        hi = hi.max(x);
                        price |= label == "单价";
                    }
                }
            }
            Ok(())
        })?;
        let sum = amount as f64 / 10000. + other;
        let valid = nums != 0 && !mixed && !price;
        // 精确金额以万分之一元整数字符串传递，避免大额在前端丢失尾数。
        let amount4 = (amounts > 0).then(|| {
            json!({"sum":amount.to_string(),"min":min.to_string(),"max":max.to_string(),"numbers":amounts})
        });
        Ok(json!({
            "count":n, "numbers":nums, "sum":valid.then_some(sum),
            "avg":valid.then_some(sum/nums as f64), "min":lo, "max":hi,
            "lines":self.count, "amount4":amount4
        }))
    }
    pub fn copy(&self, c: &Connection, skip: usize) -> Result<String> {
        let mut out = String::new();
        self.each(c, skip, 4096, |row| {
            for (i, v) in row.iter().enumerate() {
                if i > 0 {
                    out.push('\t')
                }
                out.push_str(&v.replace(['\r', '\n', '\t'], " "))
            }
            out.push_str("\r\n");
            Ok(())
        })?;
        Ok(out)
    }
    pub fn render(
        &self,
        c: &Connection,
        csv: bool,
        mut progress: impl FnMut(usize) -> Result<()>,
    ) -> Result<Vec<u8>> {
        let headers: Vec<_> = self
            .cols
            .iter()
            .map(|&j| self.table.cols[j].as_str())
            .collect();
        let mut done = 0;
        if csv {
            let mut w = csv::Writer::from_writer(vec![239, 187, 191]);
            w.write_record(&headers)?;
            self.each(c, 0, self.count, |r| {
                if done % 2048 == 0 {
                    progress(done)?
                }
                w.write_record(r.into_iter().map(csv_value))?;
                done += 1;
                Ok(())
            })?;
            progress(done)?;
            return Ok(w.into_inner()?);
        }
        if self.table.kind != TableKind::Other {
            let keys = self.table.keys();
            let selected = self
                .cols
                .iter()
                .map(|&j| keys[j].as_str())
                .collect::<Vec<_>>();
            if selected.contains(&"code") {
                let mut rows = vec![];
                let mut estimated = false;
                let pos = |k: &str| keys.iter().position(|x| x == k);
                for &(a, b, ref bits) in &self.bands {
                    for r in &self.table.rows[a..b] {
                        if rows.len() % 512 == 0 {
                            progress(rows.len())?;
                        }
                        estimated |= pos("source")
                            .is_some_and(|j| r[j].contains(crate::db::balance::SOURCE));
                        let mut row = r.clone();
                        self.sign(&mut row, bits);
                        rows.push(
                            self.cols
                                .iter()
                                .map(|&j| {
                                    if bits.contains(&j) {
                                        std::mem::take(&mut row[j])
                                    } else {
                                        String::new()
                                    }
                                })
                                .collect::<Vec<_>>(),
                        );
                    }
                }
                let title = if self.table.kind == TableKind::AuxBalance {
                    "辅助余额表"
                } else {
                    "科目余额表"
                };
                let note = if estimated {
                    format!(
                        "含{}的余额，请结合建账时点核实期初",
                        crate::db::balance::SOURCE
                    )
                } else {
                    "余额按原账列示，期末与期初加借减贷相符时联动".into()
                };
                let meta = selected
                    .iter()
                    .map(|k| json!({"role":k}))
                    .collect::<Vec<_>>();
                return crate::analysis::excel::snapshot(
                    &json!({"tableKind":if self.table.kind==TableKind::AuxBalance{"auxBalance"}else{"balance"},"title":title,"note":note,"net":self.net,"headers":headers,"rows":rows,"colMeta":meta}),
                    progress,
                );
            }
        }
        let buffer = Buffer::default();
        let mut book = Workbook::new();
        book.save_to_writer_start(buffer.clone())?;
        let head = Format::new()
            .set_bold()
            .set_font_color(0xffffff)
            .set_background_color(0x1b467c);
        let num = Format::new().set_num_format("#,##0.00##;[Red]-#,##0.00##;0.00");
        let date = Format::new().set_num_format("yyyy-mm-dd");
        for (page, start) in (0..self.count).step_by(CAP).enumerate() {
            let size = CAP.min(self.count - start);
            let sheet = book.add_worksheet_with_streaming()?;
            sheet
                .set_name(format!("查账{}", page + 1))?
                .set_freeze_panes(2, 1)?;
            for (j, h) in headers.iter().enumerate() {
                sheet.set_column_width(
                    j as u16,
                    if matches!(*h, "摘要" | "辅助项目" | "结果与差异" | "余额来源")
                    {
                        42.
                    } else {
                        18.
                    },
                )?;
            }
            sheet.write_row_with_format(0, 0, headers.iter().copied(), &head)?;
            let mut totals = vec![0i128; headers.len()];
            let mut exact = vec![true; headers.len()];
            let mut scan = 0;
            let sum = |h: &str| matches!(h, "借方金额" | "贷方金额" | "借方合计" | "贷方合计");
            if headers.iter().any(|h| sum(h)) {
                self.each(c, start, size, |r| {
                    if scan % 2048 == 0 {
                        progress(start + scan / 2)?
                    }
                    scan += 1;
                    for (j, h) in headers.iter().enumerate() {
                        if sum(h) {
                            totals[j] +=
                                crate::importer::parse::amount(&r[j])?.unwrap_or(0) as i128;
                            exact[j] &= !long(&r[j])
                        }
                    }
                    Ok(())
                })?;
            }
            for (j, h) in headers.iter().enumerate() {
                if sum(h) {
                    let l = rust_xlsxwriter::column_number_to_name(j as u16);
                    if exact[j] && !long(&totals[j].to_string()) {
                        let formula = Formula::new(format!("=SUM({l}3:{l}{})", size + 2))
                            .set_result((totals[j] as f64 / 10000.).to_string());
                        sheet.write_formula_with_format(1, j as u16, formula, &num)?;
                    } else {
                        sheet.write_string(
                            1,
                            j as u16,
                            format!(
                                "超精度，合计 {}{}.{:04}（文本）",
                                if totals[j] < 0 { "-" } else { "" },
                                totals[j].abs() / 10000,
                                totals[j].abs() % 10000
                            ),
                        )?;
                    }
                } else if j == 0 {
                    sheet.write_string(
                        1,
                        0,
                        if self.table.lines {
                            "本表合计"
                        } else {
                            "查账结果"
                        },
                    )?;
                }
            }
            self.each(c, start, size, |r| {
                let i = done - start;
                if i % 2048 == 0 {
                    progress(if scan > 0 {
                        start + (size + i) / 2
                    } else {
                        done
                    })?
                }
                for (j, v) in r.into_iter().enumerate() {
                    if v.is_empty() {
                        continue;
                    }
                    let h = headers[j];
                    let x = j as u16;
                    let y = i as u32 + 2;
                    if h == "记账日期" {
                        sheet.write_datetime_with_format(
                            y,
                            x,
                            chrono::NaiveDate::parse_from_str(&v, "%Y-%m-%d")?,
                            &date,
                        )?;
                    } else if numeric(h) && !long(&v) && v.parse::<f64>().is_ok() {
                        sheet.write_number_with_format(y, x, v.parse::<f64>()?, &num)?;
                    } else {
                        sheet.write_string(y, x, v)?;
                    }
                }
                done += 1;
                Ok(())
            })?;
        }
        book.save_to_writer_finish()?;
        drop(book);
        progress(done)?;
        let data = std::mem::take(&mut *buffer.0.lock().unwrap());
        Ok(data)
    }
}
fn csv_value(mut value: String) -> String {
    let s = value.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if s.starts_with(['=', '+', '-', '@', '＝', '＋', '－', '＠'])
        && !(s.starts_with('-') && s.parse::<f64>().is_ok_and(f64::is_finite))
    {
        value.insert(0, '\'');
    }
    value
}
pub(crate) fn long(s: &str) -> bool {
    s.replace(['-', '.'], "")
        .trim_start_matches('0')
        .trim_end_matches('0')
        .len()
        > 15
}
// 只缓存已压缩的成品，取消任务不在临时目录留下客户明文。
#[derive(Clone, Default)]
struct Buffer(Arc<Mutex<Vec<u8>>>);
impl Write for Buffer {
    fn write(&mut self, v: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().write(v)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
