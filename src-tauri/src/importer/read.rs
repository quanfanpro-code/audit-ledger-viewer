#[path="成品核验.rs"]
mod check;
use anyhow::{bail, ensure, Context, Result};
use calamine::{open_workbook_auto, Data, DataType, Reader, SheetType, SheetVisible};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};
#[derive(Serialize, Deserialize, Default)]
pub struct Sheet {
    #[serde(skip)]
    pub hidden: usize,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub notice: String,
    #[serde(default)]
    pub handoff: Option<Handoff>,
    #[serde(default)]
    pub trace: Vec<Vec<String>>,
    pub file: String,
    pub sheet: String,
    pub format: String,
    pub rows: Vec<Vec<String>>,
    #[serde(default)]
    pub merges: Vec<(usize, usize, usize, usize)>,
}
pub fn read(path: &Path) -> Result<Vec<Sheet>> {
    read_book(path, false)
}

// 核对资料可能与正式账表混放。要在读取账表说明前排除核对页，避免干扰主体和期间识别。
fn check_page(sheet: &str, data: &calamine::Range<Data>) -> bool {
    let fields: &[&str] = match sheet {
        "读取与取数说明" => &["表种", "源文件", "工作表", "字段或项目", "原表列或行号"],
        "转换规则" => &["科目编码", "科目名称", "选定维度", "规则依据", "限定公司"],
        "清洗结果核对" => &["范围", "项目", "原表或来源", "清洗结果", "差额", "核对口径"],
        "转换差异" => &["表种", "位置", "科目编码", "转换问题"],
        "分户目录" => &["公司标识", "分户目录", "序时账行数", "余额表行数"],
        "余额表来源" | "序时账来源" => {
            &["源文件", "源工作表", "源表行号", "原分录行号", "公司标识"]
        }
        _ => return false,
    };
    data.rows().take(10).any(|r| {
        r.iter()
            .map(|v| v.get_string().unwrap_or("").trim())
            .skip_while(|v| v.is_empty())
            .take(fields.len())
            .eq(fields.iter().copied())
    })
}

pub(crate) fn read_book(path: &Path, batch: bool) -> Result<Vec<Sheet>> {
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
                let sheets: Vec<_> = book
                    .sheets_metadata()
                    .iter()
                    .filter(|m| m.typ == SheetType::WorkSheet)
                    .map(|m| (m.name.clone(), m.visible != SheetVisible::Visible))
                    .collect();
                let hidden_count = sheets.iter().filter(|(_, h)| *h).count();
                let protocol=sheets.iter().any(|(n,_)|n=="账表说明");
                for (n,hidden) in &sheets {
                    if matches!(n.as_str(),"账表行标识"|"行口径"|"账表说明"){
                        ensure!(*hidden && protocol,"清洗成品须保留完整隐藏页");
                    }
                }
                let mut checks = false;
                for (sheet, hidden) in sheets {
                    let reserved = matches!(
                        sheet.as_str(),
                        "原始辅助余额" | "账表说明" | "读表结果" | "字段定位" | "金额核对"
                    );
                    let mut source = Sheet {
                        file: file.clone(),
                        sheet: sheet.clone(),
                        format: ext.clone(),
                        optional: hidden || reserved,
                        notice: if hidden {
                            "隐藏工作表，默认不计入。"
                        } else if reserved {
                            "专用工作表，默认不计入。"
                        } else {
                            ""
                        }
                        .into(),
                        ..Default::default()
                    };
                    let Ok(data) = book.worksheet_range(&sheet) else {
                        source.notice = "无法读取工作表，请检查文件是否损坏或加密。".into();
                        source.optional = true;
                        out.push(source);
                        continue;
                    };
                    if batch && check_page(&sheet, &data) {
                        checks = true;
                        continue;
                    }
                    let Some((y, x)) = data.start() else {
                        source.notice = "空白工作表。".into();
                        source.optional = true;
                        out.push(source);
                        continue;
                    };
                    if protocol && matches!(sheet.as_str(),"账表说明"|"账表行标识"|"行口径"|"余额表"){
                        ensure!((y,x)==(0,0),"成品行列偏移，请重新生成");
                        for (i,row) in data.rows().enumerate().skip(1){
                            for (j,v) in row.iter().enumerate(){
                                if matches!(v,Data::Empty){continue}
                                let number=match sheet.as_str(){
                                    "账表说明" => (j==2 && matches!(i,1|14)) || (j==3 && row[0].to_string()=="列角色"),
                                    "账表行标识"=>matches!(j,0|2|6),
                                    "行口径"=>j==0,
                                    _=>matches!(j,4..=10),
                                };
                                ensure!(if number {matches!(v,Data::Int(_)|Data::Float(_))} else {matches!(v,Data::String(_))},
                                    "{sheet} 第{}行第{}列类型不符",i+1,j+1);
                            }
                        }
                    }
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
                        calamine::Sheets::Xlsx(x) => x.merge_cells_by_sheet_name(&sheet).ok(),
                        calamine::Sheets::Xls(x) => x.merge_cells_by_sheet_name(&sheet).ok(),
                        calamine::Sheets::Xlsb(x) => x.merge_cells_by_sheet_name(&sheet).ok(),
                        _ => Some(vec![]),
                    }
                    .unwrap_or_else(|| {
                        source.notice.push_str("无法读取合并单元格，请检查表头。");
                        source.optional = true;
                        vec![]
                    })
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
                    source.merges = merges;
                    source.rows = rows;
                    out.push(source);
                }
                if checks && out.is_empty() {
                    return Ok(out);
                }
                ensure!(!out.is_empty(), "工作簿没有数据");
                out.sort_by_key(|s| s.optional);
                out[0].hidden = hidden_count;
                let trace = out.iter().find(|s| s.sheet == "原始辅助余额");
                let trace_valid = trace.and_then(|s|s.rows.first()).is_some_and(|r|
                    r.iter().map(String::as_str).eq("科目编码 科目名称 原始维度 辅助编码 辅助名称 期初净额 借方发生额 贷方发生额 期末净额 源文件 工作表 源行号".split_whitespace()));
                let trace_present = trace.is_some();
                if trace_valid {
                    let rows = trace.unwrap().rows.clone();
                    if let Some(main) = out.iter_mut().find(|s| {
                        !s.optional && matches!(s.sheet.as_str(), "余额表" | "科目余额表")
                    }) {
                        main.trace = rows;
                    }
                }
                if let Some(note) = out.iter().find(|s| s.sheet == "账表说明") {
                    ensure!(out.iter().filter(|s|!s.optional).count()==1 && (!trace_present || trace_valid),"成品表结构有误");
                    let mut h=Handoff::parse(note.rows.clone(),&out[0],trace_present)?;
                    if out[0].sheet=="余额表"{
                        h.identities=check::verify(&out,note,h.meta["金额精度"].parse()?)?;
                    }
                    out[0].handoff=Some(h);
                    out.truncate(1);
                } else if protocol{
                    bail!("无法读取账表说明，不能按普通表导入");
                }
                return Ok(out);
            }
            Err(_) if ext != "xls" => {
                bail!("读取失败，请检查文件是否损坏或加密，另存为工作簿后导入")
            }
            Err(_) => (),
        }
    }
    let bytes = fs::read(path)
        .ok()
        .context("无法打开文件，请检查位置和读取权限")?;
    ensure!(
        !bytes.starts_with(&[208, 207, 17, 224]) && !bytes.starts_with(b"PK\x03\x04"),
        "文件已损坏或受保护，请检查后另存为 .xlsx 工作簿再导入"
    );
    let text = if let Some((enc, n)) = encoding_rs::Encoding::for_bom(&bytes) {
        enc.decode(&bytes[n..]).0
    } else if let Ok(s) = std::str::from_utf8(&bytes) {
        s.into()
    } else {
        encoding_rs::GB18030.decode(&bytes).0
    };
    let msg = "无法读取导出的表格，请打开原文件并另存为 .xlsx 工作簿后导入";
    ensure!(!text.contains(['\0', '\u{fffd}']), "{msg}");
    let mut rows = vec![];
    let format = if text.trim_start().starts_with('<') {
        return markup(&text, &file).ok().context(msg);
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
            let r = rec
                .ok()
                .context("无法读取分隔文本，请检查表格列和字符编码")?;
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
        hidden: 0,
        file,
        sheet: "表1".into(),
        format: format.into(),
        rows,
        ..Default::default()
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

use std::collections::BTreeMap;
#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub(super) struct AuxOrigin {
    #[serde(rename = "对应")]
    pub labels: BTreeMap<String, String>,
    #[serde(rename = "占位")]
    pub marks: BTreeMap<String, [String; 2]>,
    #[serde(rename = "空列")]
    pub empty: Vec<String>,
}

#[derive(Serialize, Deserialize, Default)]
pub struct Handoff {
    #[serde(default)]
    pub(super) origins: BTreeMap<usize, AuxOrigin>,
    #[serde(default)]
    pub identities: Vec<Vec<String>>,
    pub meta: BTreeMap<String, String>,
    pub fields: Vec<String>,
    pub choices: BTreeMap<String, (String, String)>,
}
impl Handoff {
    fn parse(rows: Vec<Vec<String>>, s: &Sheet, trace: bool) -> Result<Self> {
        let mut h = Self::default();
        let err = "账表说明与原表不一致，请重新生成成品";
        let header = s.rows.first().context(err)?;
        ensure!(
            rows.len() >= 19 + header.len()
                && rows.iter().all(|r| r.len() == 4)
                && rows[0] == ["区块", "键", "值", "备注"],
            "{err}"
        );
        for (key,r) in "协议版本 来源工具 表类型 公司名称 公司编码 账簿名称 年度 起始期间 截止期间 发生额口径 含调整期 调整期范围 主辅判定 金额精度 主表工作表 原始辅助余额表 币种 生成批次".split_whitespace().zip(&rows[1..]){
 ensure!(r[0]=="元信息"&&r[1]==key,"{err}");
 h.meta.insert(key.into(),r[2].clone());
 }
        let m = &h.meta;
        let j = s.sheet == "序时账";
        let basis = m["发生额口径"].as_str();
        ensure!(
            m["协议版本"] == "2" && !m["币种"].is_empty() && !m["生成批次"].is_empty()
                && m["来源工具"] == "ledger-cleaner"
                && m["主表工作表"] == s.sheet
                && m["表类型"] == if j { "序时账" } else { "科目余额表" }
                && m["原始辅助余额表"] == if trace { "原始辅助余额" } else { "" }
                && matches!(m["含调整期"].as_str(), "是" | "否" | "未知")
                && (m["含调整期"] == "是") != m["调整期范围"].is_empty()
                && matches!(m["金额精度"].parse::<u8>(), Ok(0..=6)),
            "{err}"
        );
        ensure!(
            if j {
                !trace && basis == "序时账逐笔" && matches!(m["主辅判定"].as_str(), "" | "逐笔分录")
            } else {
                s.sheet == "余额表"
                    && matches!(basis, "" | "年度累计" | "本期发生" | "双组口径")
                    && m["主辅判定"]=="行标识"
            },
            "{err}"
        );
        let (start, end) = (&m["起始期间"], &m["截止期间"]);
        ensure!(start.is_empty() == end.is_empty() && start <= end, "{err}");
        let years = m["年度"].split('-').collect::<Vec<_>>();
        if !m["年度"].is_empty() {
            ensure!(
                years.len() <= 2
                    && years[0] <= years[years.len() - 1]
                    && years
                        .iter()
                        .all(|y| matches!(y.parse::<i64>(), Ok(1900..=2199))),
                "{err}"
            );
        }
        for token in m["调整期范围"].split(',').filter(|_| m["含调整期"] == "是") {
            ensure!(
                token == "年末调整"
                    || token.get(..4).is_some_and(|y|matches!(y.parse::<i64>(),Ok(1900..=2199)))
                        && (matches!(&token[4..],"AA"|"年末调整")
                            || token.len()==6 && token.bytes().all(|v|v.is_ascii_digit()) && &token[4..]>"12")
                        && (m["年度"].is_empty()
                            || (&token[..4] >= years[0] && &token[..4] <= years[years.len() - 1])),
                "{err}"
            );
        }
        for p in [start, end].into_iter().filter(|p| !p.is_empty()) {
            ensure!(
                p.get(..4).is_some_and(|y|matches!(y.parse::<i64>(),Ok(1900..=2199)))
                    && (p.len()==6 && p.bytes().all(|c|c.is_ascii_digit()) && &p[4..]!="00"
                        || matches!(&p[4..],"AA"|"年末调整") && m["调整期范围"].split(',').any(|s|s==p))
                    && (m["年度"].is_empty() || m["年度"].contains(&p[..4])),
                "{err}"
            );
        }
        let current = basis == "本期发生"
            || basis == "双组口径" && rows.get(25).is_some_and(|r| r[2] == "本期借");
        let fixed = if j {
            "日期 凭证类型 凭证号 摘要 科目编码 科目名称 借方金额 贷方金额 主辅助编码 主辅助名称 一级编码 一级科目 期间"
        } else if current {
            "科目编码 科目名称 主辅助编码 主辅助名称 期初借 期初贷 本期借 本期贷 期末借 期末贷 科目级次"
        } else {
            "科目编码 科目名称 主辅助编码 主辅助名称 期初借 期初贷 累计借 累计贷 期末借 期末贷 科目级次"
        };
        let mut fixed = fixed.split_whitespace();
        for (i, (col, r)) in header.iter().zip(&rows[19..]).enumerate() {
            ensure!(
                r[0] == "列角色" && &r[1] == col && r[3] == (i + 1).to_string(),
                "{err}"
            );
            let role = r[2].as_str();
            let field = if let Some(expected) = fixed.next() {
                ensure!(role == expected, "{err}");
                match role {
                    "主辅助编码" | "主辅助名称" => "辅助",
                    "凭证类型" => "凭证字",
                    "借方金额" | "本期借" => "借",
                    "贷方金额" | "本期贷" => "贷",
                    v => v,
                }
                .to_owned()
            } else if let Some((side, key)) = role.split_once(':') {
                let end = side.strip_prefix("维度").context(err)?;
                ensure!(
                    matches!(end, "编码" | "名称")
                        && !key.is_empty()
                        && !key.contains(['；', ':'])
                        && col
                            .strip_suffix(end)
                            .map(|v| v.strip_suffix('·').unwrap_or(v))
                            == Some(key),
                    "{err}"
                );
                format!("维度:{key}")
            } else {
                ensure!(
                    role == "其他" && !col.ends_with("编码") && !col.ends_with("名称"),
                    "{err}"
                );
                String::new()
            };
            h.fields.push(field);
        }
        ensure!(fixed.next().is_none(), "{err}");
        let mut last = "";
        let mut prev = 1;
        for r in &rows[19 + header.len()..] {
            if r[0] == "辅助原貌" {
                let n = r[1].parse::<usize>().context(err)?;
                ensure!(n > prev && !r[2].is_empty() &&
                    s.rows.get(n-1).and_then(|row|row.get(if j {4}else{0})) == Some(&r[2]),
                    "辅助原貌与主表行号或科目不符");
                let raw: AuxOrigin = serde_json::from_str(&r[3]).context(err)?;
                let valid = |key:&str| !key.trim().is_empty() && !key.contains(['；',':','\0']);
                let mut used = std::collections::BTreeSet::new();
                for (k, label) in &raw.labels {
                    ensure!(valid(label) && h.fields.contains(&format!("维度:{k}")) && used.insert(label),"{err}");
                }
                for key in raw.marks.keys().chain(&raw.empty) {
                    ensure!(valid(key) && used.insert(key), "{err}");
                }
                ensure!(!used.is_empty() && raw.marks.values().all(|v| v.iter().any(|s| !s.is_empty())), "{err}");
                h.origins.insert(n-1,raw);
                prev=n;
                continue;
            }
            ensure!(
                prev == 1 && r[0] == "科目主辅助"
                    && r[1].as_str() > last
                    && !r[2].is_empty()
                    && !r[3].is_empty(),
                "{err}"
            );
            last = &r[1];
            h.choices.insert(r[1].clone(), (r[2].clone(), r[3].clone()));
        }
        Ok(h)
    }
}
