use anyhow::{bail, ensure, Context, Result};
use calamine::{open_workbook_auto, Data, DataType, Reader};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};
#[derive(Serialize, Deserialize, Default)]
pub struct Sheet {
    pub file: String,
    pub sheet: String,
    pub format: String,
    pub rows: Vec<Vec<String>>,
    #[serde(default)]
    pub merges: Vec<(usize, usize, usize, usize)>,
}
pub fn read(path: &Path) -> Result<Vec<Sheet>> {
    let file = path
        .file_name()
        .context("缺少文件名")?
        .to_string_lossy()
        .to_string();
    let ext = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    if ext != "csv" {
        match open_workbook_auto(path) {
            Ok(mut book) => {
                let mut out = vec![];
                for sheet in book.sheet_names() {
                    let data = book
                        .worksheet_range(&sheet)
                        .with_context(|| format!("无法读取工作表 {sheet}"))?;
                    let Some((y, x)) = data.start() else { continue };
                    let mut rows = vec![vec![]; y as usize];
                    for row in data.rows() {
                        let mut cells = vec![String::new(); x as usize];
                        cells.extend(row.iter().map(|v| {
                            match v {
                                Data::DateTime(_) => v
                                    .as_date()
                                    .map(|d| d.to_string())
                                    .unwrap_or_else(|| v.to_string()),
                                _ => v.to_string(),
                            }
                        }));
                        rows.push(cells);
                    }
                    let merges = match &mut book {
                        calamine::Sheets::Xlsx(x) => x.merge_cells_by_sheet_name(&sheet)?,
                        calamine::Sheets::Xls(x) => x.merge_cells_by_sheet_name(&sheet)?,
                        calamine::Sheets::Xlsb(x) => x.merge_cells_by_sheet_name(&sheet)?,
                        _ => vec![],
                    }
                    .into_iter()
                    .map(|m| {
                        (
                            m.start.0 as usize,
                            m.start.1 as usize,
                            m.end.0 as usize,
                            m.end.1 as usize,
                        )
                    })
                    .collect();
                    out.push(Sheet {
                        file: file.clone(),
                        sheet,
                        format: ext.clone(),
                        rows,
                        merges,
                    });
                }
                ensure!(!out.is_empty(), "工作簿没有数据");
                return Ok(out);
            }
            Err(e) if ext != "xls" => bail!("读取失败，请用 Excel 另存为 .xlsx 后导入。{e}"),
            Err(_) => (),
        }
    }
    let bytes = fs::read(path)?;
    ensure!(
        !bytes.starts_with(&[208, 207, 17, 224]) && !bytes.starts_with(b"PK\x03\x04"),
        "旧格式损坏或受保护，请用 Excel 另存为 .xlsx 后导入"
    );
    let text = if let Some((enc, n)) = encoding_rs::Encoding::for_bom(&bytes) {
        enc.decode(&bytes[n..]).0
    } else if let Ok(s) = std::str::from_utf8(&bytes) {
        s.into()
    } else {
        encoding_rs::GB18030.decode(&bytes).0
    };
    let msg = "该文件实为网页、XML 或文本导出格式，请用 Excel 另存为 .xlsx 后导入";
    ensure!(!text.contains(['\0', '\u{fffd}']), "{msg}");
    let mut rows = vec![];
    let format = if text.trim_start().starts_with('<') {
        return markup(&text, &file).context(msg);
    } else {
        let sep = [',', '\t', ';', '|']
            .into_iter()
            .max_by_key(|&s| {
                text.lines()
                    .take(30)
                    .map(|l| l.matches(s).count())
                    .filter(|&n| n > 0)
                    .fold((0, 0), |(lines, width), n| (lines + 1, width + n))
            })
            .unwrap();
        let mut csv = csv::ReaderBuilder::new()
            .delimiter(sep as u8)
            .has_headers(false)
            .flexible(true)
            .from_reader(text.as_bytes());
        for rec in csv.records() {
            let r = rec?;
            if let Some(p) = r.position() {
                let n = p.line() as usize;
                if n > rows.len() + 1 {
                    rows.resize_with(n - 1, Vec::new)
                }
            }
            rows.push(r.iter().map(str::to_owned).collect());
        }
        if ext == "xls" {
            "文本"
        } else {
            "CSV"
        }
    };
    ensure!(rows.iter().any(|r| r.len() > 1), "{msg}");
    Ok(vec![Sheet {
        file,
        sheet: "表1".into(),
        format: format.into(),
        rows,
        merges: vec![],
    }])
}

fn markup(text: &str, file: &str) -> Result<Vec<Sheet>> {
    use quick_xml::{escape::unescape, events::Event, Reader};
    let html = Regex::new("(?i)<(?:table|tr)\\b")?.is_match(text)
        && !Regex::new("(?i)<(?:\\w+:)?workbook\\b")?.is_match(text);
    let normalized;
    let text = if html {
        normalized = Regex::new(r"(?i)<(meta|link|br|hr|col|img)\b([^>]*[^/>])?>")?
            .replace_all(text, "<$1$2/>");
        normalized.as_ref()
    } else {
        text
    };
    let mut parser = Reader::from_str(text);
    parser.config_mut().expand_empty_elements = true;
    let mut sheets = vec![];
    let mut sheet = Sheet::default();
    let (mut table, mut row, mut cell, mut data) = (false, false, false, false);
    let mut occupied = Vec::<usize>::new();
    let mut col = 0;
    let mut x = 0;
    let mut cells = 0usize;
    let mut depth = 0usize;
    let mut rows = 0usize;
    loop {
        match parser.read_event()? {
            Event::Start(e) => {
                depth += 1;
                ensure!(depth <= 256, "表格嵌套过深");
                let tag = e.name().0.rsplit(':').next().unwrap().to_ascii_lowercase();
                let mut idx = None;
                let (mut across, mut down) = (1usize, 1usize);
                if matches!(tag.as_str(), "worksheet" | "row" | "td" | "th" | "cell") {
                    for a in if html {
                        e.html_attributes()
                    } else {
                        e.attributes()
                    } {
                        let a = a?;
                        let value = &a.value;
                        match a
                            .key
                            .0
                            .rsplit(':')
                            .next()
                            .unwrap()
                            .to_ascii_lowercase()
                            .as_str()
                        {
                            "name" if tag == "worksheet" => {
                                sheet.sheet = unescape(value)?.into_owned()
                            }
                            "index" => idx = Some(value.parse::<usize>()?),
                            "colspan" => across = value.parse()?,
                            "rowspan" => down = value.parse()?,
                            "mergeacross" => across = value.parse::<usize>()?.saturating_add(1),
                            "mergedown" => down = value.parse::<usize>()?.saturating_add(1),
                            _ => (),
                        }
                    }
                }
                match tag.as_str() {
                    "table" => {
                        ensure!(!table && !row && sheet.rows.is_empty(), "嵌套或多表");
                        table = true;
                    }
                    "tr" | "row" => {
                        ensure!(!row && (!html || table), "行嵌套");
                        let n = idx.unwrap_or(sheet.rows.len() + 1);
                        ensure!(n > sheet.rows.len() && n <= 1048576, "行号越界");
                        rows += n - sheet.rows.len();
                        ensure!(rows <= 5_000_000, "工作簿稀疏行过多");
                        sheet.rows.resize_with(n, Vec::new);
                        row = true;
                        col = 0;
                    }
                    "td" | "th" | "cell" => {
                        ensure!(
                            row && !cell
                                && across > 0
                                && down > 0
                                && across <= 16384
                                && down <= 1048576,
                            "无效合并"
                        );
                        let y = sheet.rows.len() - 1;
                        while occupied.get(col).is_some_and(|&until| until > y) {
                            col += 1
                        }
                        if let Some(j) = idx {
                            ensure!(j > col && j <= 16384, "列号越界");
                            col = j - 1
                        }
                        let end = col + across;
                        ensure!(end <= 16384 && y + down <= 1048576, "表格越界");
                        occupied.resize(occupied.len().max(end), 0);
                        ensure!(
                            occupied[col..end].iter().all(|&until| until <= y),
                            "单元格重叠"
                        );
                        occupied[col..end].fill(y + down);
                        if across > 1 || down > 1 {
                            sheet.merges.push((y, col, y + down - 1, end - 1))
                        }
                        cells += end - sheet.rows[y].len();
                        ensure!(cells <= 32_000_000, "稀疏表过大");
                        sheet.rows[y].resize(end, String::new());
                        x = col;
                        col = end;
                        cell = true;
                    }
                    "data" if cell => data = true,
                    "br" if cell => sheet.rows.last_mut().unwrap()[x].push('\n'),
                    "script" | "style" | "comment" if cell => bail!("复杂单元格"),
                    _ => (),
                }
            }
            Event::Text(v) if cell && (html || data) => {
                sheet.rows.last_mut().unwrap()[x].push_str(&v)
            }
            Event::CData(v) if cell => sheet.rows.last_mut().unwrap()[x].push_str(&v),
            Event::GeneralRef(v) if cell && (html || data) => {
                let out = &mut sheet.rows.last_mut().unwrap()[x];
                if &*v == "nbsp" {
                    out.push(' ')
                } else {
                    out.push_str(&unescape(&format!("&{};", &*v))?)
                }
            }
            Event::End(e) => {
                depth = depth.checked_sub(1).context("多余的结束标记")?;
                match e
                    .name()
                    .0
                    .rsplit(':')
                    .next()
                    .unwrap()
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "data" => data = false,
                    "td" | "th" | "cell" => cell = false,
                    "row" | "tr" => row = false,
                    "table" => table = false,
                    "worksheet" => {
                        ensure!(!table && !row && !cell, "工作表嵌套错误");
                        if !sheet.rows.is_empty() {
                            sheets.push(std::mem::take(&mut sheet))
                        }
                        occupied.clear();
                    }
                    _ => (),
                }
            }
            Event::Eof => break,
            _ => (),
        }
    }
    ensure!(depth == 0 && !table && !row && !cell, "表格不完整");
    if !sheet.rows.is_empty() {
        sheets.push(sheet)
    }
    ensure!(
        sheets.iter().any(|s| s.rows.iter().any(|r| r.len() > 1)),
        "未识别表格"
    );
    for (i, s) in sheets.iter_mut().enumerate() {
        if s.sheet.is_empty() {
            s.sheet = format!("表{}", i + 1)
        }
        s.file = file.into();
        s.format = if html { "HTML" } else { "XML" }.into();
    }
    Ok(sheets)
}
