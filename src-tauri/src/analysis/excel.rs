use super::*;

use rust_xlsxwriter::{column_number_to_name as col, Format, Formula, Workbook, Worksheet};
fn write(s: &mut Worksheet, y: u32, x: u16, n: &Node, refs: Option<Vec<String>>) -> Result<()> {
    let style = Format::new().set_num_format(if n.percent {
        "0.00%;[Red]-0.00%;0.00%"
    } else {
        "#,##0.00##;[Red]-#,##0.00##;0.00"
    });
    if n.unsafe_num {
        let raw = if n.raw.is_empty() {
            n.value.map(|x| x.to_string()).unwrap_or_default()
        } else {
            n.raw.clone()
        };
        s.write_string(y, x, raw)?;
    } else if let Some(args) = refs.filter(|_| !n.op.is_empty()) {
        let mut body = expression(&n.op, &args);
        // 按账套金额精度消除浮点尾差，避免零差额在排名和同比中变为非零。
        if n.name == "平衡差额" && n.op == "sub" {
            body = format!("ROUND({body},4)");
        }
        let check = if args.is_empty() {
            body
        } else {
            let count = args
                .chunks(200)
                .map(|c| format!("COUNT({})", c.join(",")))
                .collect::<Vec<_>>()
                .join("+");
            format!(r#"IF({count}={},{},"")"#, args.len(), body)
        };
        let formula = format!(r#"=IFERROR({check},"")"#);
        ensure!(
            formula.chars().count() <= 8192,
            "{}引用过多，需分组汇总",
            n.name
        );
        let f = Formula::new(formula).set_result(
            n.value
                .map(|v| v.to_string())
                .unwrap_or_else(|| n.raw.clone()),
        );
        s.write_formula_with_format(y, x, f, &style)?;
    } else if let Some(v) = n.value {
        s.write_number_with_format(y, x, v, &style)?;
    } else if !n.raw.is_empty() {
        s.write_string(y, x, &n.raw)?;
    }
    Ok(())
}
fn selected(a: &Value, len: usize) -> Result<Vec<usize>> {
    let ids = if a.is_array() {
        serde_json::from_value::<Vec<usize>>(a.clone())?
    } else {
        (0..len).collect()
    };
    ensure!(
        ids.iter().all(|&i| i < len) && ids.iter().collect::<Set<_>>().len() == ids.len(),
        "选区已改变，请刷新"
    );
    Ok(ids)
}
pub fn render(
    g: &Graph,
    sheets: &[Sheet],
    a: &Value,
    mut progress: impl FnMut(usize) -> Result<()>,
) -> Result<Vec<u8>> {
    let mut book = Workbook::new();
    let mut base = Worksheet::new();
    base.set_formula_result_default("")
        .set_name("计算基准")?
        .set_column_width(0, 54)?
        .set_column_width(1, 32)?
        .set_column_width(2, 24)?;
    base.write_row(0, 0, ["来源 / 冻结的原口径", "主分母 / 状态", "基准值"])?;
    let value_col = 2;
    let rects: Vec<[usize; 4]> = if a["rects"].is_null() {
        Vec::new()
    } else {
        serde_json::from_value(a["rects"].clone())?
    };
    let includes = |i, j| {
        rects.is_empty()
            || rects
                .iter()
                .any(|&[r, c, end, last]| (r..=end).contains(&i) && (c..=last).contains(&j))
    };
    let mut selections = vec![];
    for t in sheets {
        let rows = selected(&a["rowsSelected"], t.rows.len())?;
        let cols = selected(&a["colsSelected"], t.headers.len())?;
        ensure!(cols.len() < 16384, "超过 Excel 列数限制");
        ensure!(
            rects.iter().all(|&[r, c, end, last]| r <= end
                && c <= last
                && end < t.rows.len()
                && last < t.headers.len()),
            "选区已改变，请刷新"
        );
        let partial = rows.len() != t.rows.len()
            || cols.len() != t.headers.len()
            || !rects.is_empty() && rows.iter().any(|&i| cols.iter().any(|&j| !includes(i, j)));
        ensure!(
            !partial || matches!(a["exportScope"].as_str(), Some("选区" | "搜索筛选")),
            "局部导出须指定选区或搜索筛选"
        );
        selections.push((rows, cols, partial));
    }
    let mut shared = Map::new();
    let mut line = 1;
    let mut count = 0;
    let head = Format::new()
        .set_bold()
        .set_font_color(0xffffff)
        .set_background_color(0x20476b)
        .set_text_wrap();
    for (t, (rows, cols, partial)) in sheets.iter().zip(&selections) {
        if !t.base.is_empty() {
            let current = a["structureCategory"] == t.title
                || (strv(&a["structureCategory"]).is_empty() && t.title == "资产结构");
            base.write_string(
                line,
                0,
                format!(
                    "{} · {} · {}",
                    t.title,
                    if current {
                        "当前选择"
                    } else {
                        "默认口径"
                    },
                    if *partial {
                        strv(&a["exportScope"])
                    } else {
                        "整表"
                    }
                ),
            )?;
            base.write_string(line, 1, &t.base)?;
            line += 1;
            if !*partial {
                for (y, &i) in rows.iter().enumerate() {
                    for (x, &j) in cols.iter().enumerate() {
                        let id = t.rows[i][j];
                        if id != 0 && (j == 0 || t.columns[j - 1] != t.columns[j]) {
                            shared.entry(id).or_insert_with(|| {
                                format!("'{}'!{}{}", t.title, col(x as u16 + 1), y + 3)
                            });
                        }
                    }
                }
            }
        }
    }
    for (t, (rows, cols, partial)) in sheets.iter().zip(selections) {
        for (part, chunk) in rows
            .chunks(crate::exporter::CAP)
            .chain(rows.is_empty().then_some(&[][..]))
            .enumerate()
        {
            let name = if part == 0 {
                t.title.clone()
            } else {
                format!("{}{}", t.title, part + 1)
            };
            let s = book.add_worksheet();
            s.set_formula_result_default("")
                .set_name(&name)?
                .set_freeze_panes(2, 1)?
                .set_column_width(0, 36)?
                .set_row_height(1, 46)?;
            let warning = if g.0.iter().any(|n| n.unsafe_num) {
                " · 超过15位有效数字及相关结果保留文本，不精确重算"
            } else {
                ""
            };
            let frozen =
                g.0.iter()
                    .filter(|n| n.reason.starts_with("Excel 精度保护"))
                    .map(|n| n.name.as_str())
                    .collect::<Set<_>>();
            let notice = if frozen.is_empty() {
                String::new()
            } else {
                format!(
                    " · Excel 精度保护，{}保留程序值，不联动重算",
                    frozen.into_iter().take(10).collect::<Vec<_>>().join("、")
                )
            };
            s.write_string(
                0,
                0,
                format!(
                    "{}{}{}{}",
                    t.note,
                    warning,
                    notice,
                    if partial {
                        " · 局部导出，未列基准冻结"
                    } else {
                        ""
                    }
                ),
            )?;
            s.write_string_with_format(
                1,
                0,
                if t.first.is_empty() {
                    "项目"
                } else {
                    &t.first
                },
                &head,
            )?;
            for (x, &j) in cols.iter().enumerate() {
                let h = &t.headers[j];
                let x = x as u16 + 1;
                s.set_column_width(x, if h.chars().count() > 14 { 27 } else { 19 })?
                    .write_string_with_format(1, x, h, &head)?;
            }
            let mut refs = if !t.base.is_empty() {
                shared.clone()
            } else {
                Map::new()
            };
            for (y, &i) in chunk.iter().enumerate() {
                for (x, &j) in cols.iter().enumerate() {
                    if !includes(i, j) {
                        continue;
                    }
                    let id = t.rows[i][j];
                    if id != 0 {
                        refs.entry(id)
                            .or_insert_with(|| format!("'{name}'!{}{}", col(x as u16 + 1), y + 3));
                    }
                }
            }
            let mut queue = vec![];
            let mut args = |n: &Node, refs: &mut Map<Id, String>, queue: &mut Vec<(Id, u32)>| {
                n.deps
                    .iter()
                    .map(|&d| {
                        refs.entry(d)
                            .or_insert_with(|| {
                                queue.push((d, line));
                                line += 1;
                                format!("'计算基准'!{}{line}", col(value_col))
                            })
                            .clone()
                    })
                    .collect::<Vec<_>>()
            };
            for (y, &i) in chunk.iter().enumerate() {
                if count % 512 == 0 {
                    progress(count)?
                }
                let y = y as u32 + 2;
                // 局部快照可能只选了金额列，仍按金额精度规则写入首列。
                if a["colMeta"][0]["role"] == "amount" {
                    let mut first = Graph::default();
                    let id = first.input(&t.first, &t.names[i]);
                    write(s, y, 0, &first.0[id], None)?;
                } else {
                    s.write_string(y, 0, &t.names[i])?;
                }
                for (x, &j) in cols.iter().enumerate() {
                    if !includes(i, j) {
                        continue;
                    }
                    let id = t.rows[i][j];
                    if id == 0 {
                        continue;
                    }
                    let n = &g.0[id];
                    if n.state == State::缺依据 && !t.columns.is_empty() {
                        s.write_string(y, x as u16 + 1, "缺依据")?;
                        continue;
                    }
                    if let Some(link) = refs
                        .get(&id)
                        .filter(|r| !r.starts_with(&format!("'{name}'!")))
                    {
                        if n.value.is_some() && !n.unsafe_num {
                            let linked = Node {
                                op: "sum".into(),
                                ..n.clone()
                            };
                            write(s, y, x as u16 + 1, &linked, Some(vec![link.clone()]))?;
                            continue;
                        }
                    }
                    let mut deps = args(n, &mut refs, &mut queue);
                    // 局部占比不反推全表分母，比较数取导出时的原值。
                    if partial
                        && (n.name.starts_with("占") && n.op == "ratio"
                            || n.op == "rate"
                            || n.op == "pp"
                            || n.name == "变动"
                            || n.op == "cagr")
                        && n.deps.len() >= 2
                    {
                        let d = n.deps[1];
                        if refs.get(&d).is_some_and(|v| !v.starts_with("'计算基准'!")) {
                            let mut frozen = Map::new();
                            let one = Node {
                                deps: vec![d],
                                ..Default::default()
                            };
                            deps[1] = args(&one, &mut frozen, &mut queue)[0].clone()
                        }
                    }
                    let links = deps
                        .into_iter()
                        .map(|v| {
                            v.strip_prefix(&format!("'{name}'!"))
                                .unwrap_or(&v)
                                .to_string()
                        })
                        .collect();
                    write(s, y, x as u16 + 1, n, Some(links))?;
                }
                count += 1
            }
            if partial && t.title == "期间费用分析" {
                // 选出的费用明细只汇总一次，分母仍引用计算基准。
                let mut y = chunk.len() as u32 + 2;
                let start = y;
                for group in FEES {
                    let selected = chunk
                        .iter()
                        .enumerate()
                        .filter(|(_, i)| t.names[**i].starts_with(&format!("{group} · ")))
                        .map(|(j, &i)| (j, i))
                        .collect::<Vec<_>>();
                    if selected.is_empty() {
                        continue;
                    }
                    s.write_string(y, 0, format!("{group} · 选区小计"))?;
                    for (x, &j) in cols.iter().enumerate() {
                        if t.roles.get(j).map(String::as_str) != Some("value") {
                            continue;
                        }
                        let letter = col(x as u16 + 1);
                        let mut sum = None;
                        for &(_, i) in &selected {
                            if !includes(i, j) {
                                continue;
                            }
                            let cell = &g.0[t.rows[i][j]];
                            if let Some(v) = cell.value {
                                sum = Some(sum.unwrap_or(0.) + v);
                            }
                        }
                        if let Some(v) = sum {
                            let begin = selected[0].0 + 3;
                            let end = selected.last().unwrap().0 + 3;
                            let f = Formula::new(format!("SUM({letter}{begin}:{letter}{end})"))
                                .set_result(v.to_string());
                            if selected
                                .iter()
                                .any(|&(_, i)| includes(i, j) && g.0[t.rows[i][j]].unsafe_num)
                            {
                                s.write_string(y, x as u16 + 1, v.to_string())?;
                            } else {
                                s.write_formula_with_format(
                                    y,
                                    x as u16 + 1,
                                    f,
                                    &Format::new().set_num_format("#,##0.00##"),
                                )?;
                            }
                        }
                    }
                    y += 1
                }
                if y > start {
                    s.write_string(y, 0, "选区费用合计")?;
                    for (x, &j) in cols.iter().enumerate() {
                        if t.roles.get(j).map(String::as_str) != Some("value") {
                            continue;
                        }
                        let values = chunk
                            .iter()
                            .filter(|&&i| {
                                includes(i, j)
                                    && FEES
                                        .iter()
                                        .any(|k| t.names[i].starts_with(&format!("{k} · ")))
                            })
                            .map(|&i| &g.0[t.rows[i][j]])
                            .collect::<Vec<_>>();
                        let letter = col(x as u16 + 1);
                        let sum = values.iter().filter_map(|n| n.value).reduce(|a, b| a + b);
                        if let Some(v) = sum {
                            let f = Formula::new(format!("SUM({letter}{}:{letter}{y})", start + 1))
                                .set_result(v.to_string());
                            if values.iter().any(|n| n.unsafe_num) {
                                s.write_string(y, x as u16 + 1, v.to_string())?;
                            } else {
                                s.write_formula_with_format(
                                    y,
                                    x as u16 + 1,
                                    f,
                                    &Format::new().set_num_format("#,##0.00##"),
                                )?;
                            }
                        }
                    }
                }
            }
            let mut pos = 0;
            while pos < queue.len() {
                let (d, y) = queue[pos];
                pos += 1;
                let n = &g.0[d];
                base.write_string(y, 0, format!("{name} · {}", n.name))?;
                let links = (!partial).then(|| args(n, &mut refs, &mut queue));
                if !n.reason.is_empty() {
                    base.write_string(y, 1, &n.reason)?;
                }
                write(&mut base, y, value_col, n, links)?;
            }
        }
    }
    if line > 1 {
        book.push_worksheet(base)
    }
    progress(count)?;
    Ok(book.save_to_buffer()?)
}
fn text(g: &mut Graph, name: &str, s: &str) -> Id {
    g.push(Node {
        name: name.into(),
        raw: s.into(),
        ..Default::default()
    })
}
// 老前端只有表头。先统一转成与新接口相同的字段描述。
fn columns(a: &Value, h: &[String], report: bool) -> Result<Vec<Value>> {
    if let Some(raw) = a["colMeta"].as_array() {
        let mut meta = raw.clone();
        if meta.len() + 1 == h.len() {
            meta.insert(0, json!({"role":"item"}));
        }
        ensure!(
            meta.len() == h.len() && meta.iter().all(Value::is_object),
            "列定义与表头不符"
        );
        return Ok(meta);
    }
    let title = strv(&a["title"]);
    let mut meta = vec![];
    for (i, label) in h.iter().enumerate() {
        let mut role = match label.as_str() {
            "年月" | "时点" => "period",
            "编码" | "科目编码" => "code",
            "辅助项目" => "dims",
            "期初方向" => "openDir",
            "方向" if title == "月间" && h.get(i + 1).is_some_and(|x| x == "月初余额") => {
                "openDir"
            }
            "方向" => "dir",
            "月初余额" | "期初余额" => "opening",
            "月末余额" | "期末余额" => "closing",
            "借方发生" => "dr",
            "贷方发生" => "cr",
            "净发生额" => "net",
            "净额同比" => "yoy",
            "净额环比" => "mom",
            "转入金额" => "amount",
            "增值税" => "vat",
            "科目对" => "group",
            "报表项目" => "target",
            "状态" => "status",
            _ => "",
        };
        let mut period = "";
        if title == "月间" {
            if let Some((group, k)) = label.rsplit_once(" · ") {
                period = group;
                role = match k {
                    "借" => "dr",
                    "贷" => "cr",
                    "净" => "net",
                    _ => role,
                };
            }
        }
        let mut col = json!({"role":role,"period":period});
        if report && i > 0 && (label.ends_with("增减") || label.contains("变动率")) {
            let base = if title == "资产负债表" {
                Some(1)
            } else {
                h.iter().position(|x| x.contains("年同期"))
            };
            col = json!({"formulaRole":if label.ends_with("增减"){"delta"}else{"rate"},"currentCol":a["current"].as_u64().unwrap_or(1),"baseCol":base});
        }
        meta.push(col)
    }
    Ok(meta)
}
fn comparisons(g: &mut Graph, t: &mut Sheet, meta: &[Value], a: &Value) -> Result<()> {
    for (i, m) in meta.iter().enumerate().skip(1) {
        let op = match strv(&m["formulaRole"]) {
            "delta" | "change" | "diff" => "sub",
            "rate" | "growth" | "yoy" => "rate",
            "pp" => "pp",
            _ => continue,
        };
        let current = m["currentCol"]
            .as_u64()
            .map(|n| n as usize)
            .or_else(|| {
                meta.iter()
                    .enumerate()
                    .skip(1)
                    .position(|(_, v)| {
                        v["formulaRole"].is_null()
                            && v["year"] == m["year"]
                            && (m["period"].is_null() || v["period"] == m["period"])
                    })
                    .map(|x| x + 1)
            })
            .context("缺少本期列")?;
        let base = m["baseCol"].as_u64().unwrap_or(0) as usize;
        ensure!(
            current > 0
                && current < meta.len()
                && base < meta.len()
                && current != i
                && base != i
                && base != current,
            "比较列错误"
        );
        for cells in &mut t.rows {
            let old = if base == 0 || a["comparable"] == false || m["comparable"] == false {
                0
            } else {
                cells[base - 1]
            };
            cells[i - 1] = g.op("变动", op, &[cells[current - 1], old]);
        }
    }
    Ok(())
}
fn table(g: &mut Graph, a: &Value) -> Result<Sheet> {
    let headers: Vec<String> = serde_json::from_value(a["headers"].clone())?;
    ensure!(!headers.is_empty(), "缺少表头");
    let title = strv(&a["title"]);
    let title = if title.is_empty() {
        "分析明细"
    } else {
        title
    };
    let kind = strv(&a["tableKind"]);
    let balance =
        matches!(kind, "balance" | "auxBalance") || matches!(title, "科目余额表" | "辅助余额表");
    let monthly = kind == "monthly" || title == "月间";
    let bs = kind == "balanceSheet" || title == "资产负债表";
    let report = bs
        || kind == "incomeStatement"
        || matches!(title, "利润表" | "业务活动表" | "收益及收益分配表")
        || a["forms"].is_object();
    let meta = columns(a, &headers, report)?;
    ensure!(title != "勾稽" || headers.len() >= 7, "勾稽列数错误");
    let mut t = Sheet {
        first: headers[0].clone(),
        title: title.into(),
        note: a["note"].as_str().unwrap_or(title).into(),
        headers: headers[1..].to_vec(),
        ..Default::default()
    };
    let rows: Vec<Vec<String>> = serde_json::from_value(a["rows"].clone())?;

    let report_info = |j: usize| {
        if meta[j]["catalog"].is_object() {
            &meta[j]
        } else {
            arr(&a["metadata"]).get(j - 1).unwrap_or(a)
        }
    };
    for (i, row) in rows.iter().enumerate() {
        ensure!(row.len() == headers.len(), "第{}行列数不符", i + 1);
        t.names.push(row[0].clone());
        let mut cells = vec![];
        for (j, v) in row.iter().enumerate().skip(1) {
            let h = &headers[j];
            let clean = v.replace(',', "");
            let percent = clean.ends_with('%');
            let numeric = matches!(
                strv(&meta[j]["role"]),
                "amount"
                    | "vat"
                    | "opening"
                    | "dr"
                    | "cr"
                    | "closing"
                    | "net"
                    | "qty"
                    | "price"
                    | "yoy"
                    | "mom"
            ) || report
                || balance && crate::db::query::numeric(h)
                || monthly
                    && meta[j]["role"] == ""
                    && v.parse::<f64>().is_ok()
                    && a["colMeta"].is_null()
                    && !headers.iter().any(|k| k == "科目编码")
                || matches!(
                    h.as_str(),
                    "借方金额"
                        | "贷方金额"
                        | "转入金额"
                        | "可转余额"
                        | "增值税"
                        | "发生额"
                        | "金额"
                        | "列示金额"
                        | "结转净额"
                        | "取数金额"
                        | "原账借减贷"
                        | "排除结转"
                        | "待核净额"
                        | "期末借减贷"
                )
                || title == "勾稽";
            let id = if numeric && percent {
                let id = g.input(
                    h,
                    &(clean.trim_end_matches('%').parse::<f64>()? / 100.).to_string(),
                );
                g.0[id].percent = true;
                g.0[id].unsafe_num = false;
                id
            } else if report && meta[j]["formulaRole"].is_null() {
                let info = report_info(j);
                let point = bs.then(|| {
                    if h == "年初" || meta[j]["role"] == "opening" {
                        info["coverage"]["from"].as_i64().unwrap_or_default() - 1
                    } else {
                        info["coverage"]["to"].as_i64().unwrap_or_default()
                    }
                });
                g.report_input(info, &row[0], &row[0], &clean, point)
            } else if numeric {
                g.input(&row[0], &clean)
            } else {
                text(g, h, v)
            };
            cells.push(id)
        }
        t.rows.push(cells)
    }
    let pos = |key: &str| meta.iter().position(|x| x["role"] == key);
    if balance || monthly {
        if let (Some(open), Some(dr), Some(cr), Some(end)) =
            (pos("opening"), pos("dr"), pos("cr"), pos("closing"))
        {
            ensure!(
                [open, dr, cr, end].iter().all(|&j| j > 0),
                "余额列不能是名称列"
            );
            let mut parents = Map::<usize, Vec<usize>>::new();
            if title == "科目余额表" || kind == "balance" {
                let indices = t
                    .names
                    .iter()
                    .enumerate()
                    .map(|(i, k)| (k.as_str(), i))
                    .collect::<Map<_, _>>();
                for (k, &i) in &indices {
                    if let Some(p) = k
                        .char_indices()
                        .rev()
                        .filter(|(j, _)| *j > 0)
                        .find_map(|(j, _)| indices.get(&k[..j]))
                    {
                        parents.entry(*p).or_default().push(i)
                    }
                }
            }
            for (i, cells) in t.rows.iter().enumerate() {
                if let Some(children) = parents.get(&i) {
                    for j in [dr - 1, cr - 1] {
                        bind(
                            g,
                            cells[j],
                            "sum",
                            children.iter().map(|&n| t.rows[n][j]).collect(),
                        )
                    }
                }
                if let [Some(o), Some(d), Some(c), Some(e)] =
                    [open, dr, cr, end].map(|j| g.0[cells[j - 1]].value)
                {
                    let credit =
                        a["net"] != true && pos("openDir").is_some_and(|j| rows[i][j] == "贷");
                    let side = pos("dir").filter(|&x| x > 0);
                    let closing = if a["net"] != true && side.is_some_and(|j| rows[i][j] == "贷") {
                        -e
                    } else {
                        e
                    };
                    let start = if credit { -o } else { o };
                    if (start + d - c - closing).abs() < 0.00005 {
                        let expr = format!("{}@0@+@1@-@2@", if credit { "-" } else { "" });
                        let deps = [open, dr, cr].map(|j| cells[j - 1]);
                        let unsafe_num = deps.iter().any(|&id| g.0[id].unsafe_num);
                        for j in [Some(end), side].into_iter().flatten() {
                            let n = &mut g.0[cells[j - 1]];
                            n.op = if j != end {
                                format!(r#"IF({expr}=0,"平",IF({expr}>0,"借","贷"))"#)
                            } else if side.is_some() && a["net"] != true {
                                format!("ABS({expr})")
                            } else {
                                expr.clone()
                            };
                            n.deps = deps.to_vec();
                            n.unsafe_num |= unsafe_num;
                        }
                    }
                }
            }
        }
    }
    if report {
        for j in 0..t.headers.len() {
            if !meta[j + 1]["formulaRole"].is_null() {
                continue;
            }
            let mut ids = t
                .names
                .iter()
                .enumerate()
                .map(|(i, k)| (k.clone(), t.rows[i][j]))
                .collect::<Map<_, _>>();
            let info = report_info(j + 1);
            if let Some(inputs) = info["inputs"].as_object() {
                for (k, v) in inputs {
                    ids.entry(k.clone()).or_insert_with(|| g.input(k, strv(v)));
                }
            }
            let mut r = json!({"presentationParts":info["presentationParts"],"catalog":info["catalog"],"accounts":info["accounts"],"settings":info["settings"]});
            if a["metadata"].is_null() && a["forms"].is_object() {
                r["settings"] = json!({"forms":a["forms"]})
            }
            connect(g, &mut ids, &r, true)?;
        }
    } else if monthly {
        for (j, m) in meta.iter().enumerate().skip(1) {
            let role = strv(&m["role"]);
            if role == "net" || m["formulaRole"] == "net" {
                let find = |k: &str| {
                    meta.iter()
                        .enumerate()
                        .skip(1)
                        .find(|(_, x)| {
                            x["period"] == m["period"]
                                && x["year"] == m["year"]
                                && x["role"] == k
                                && x["code"] == m["code"]
                        })
                        .map(|(i, _)| i - 1)
                };
                if let (Some(dr), Some(cr)) = (find("dr"), find("cr")) {
                    for ids in &mut t.rows {
                        ids[j - 1] = g.op("净发生额", "sub", &[ids[dr], ids[cr]]);
                    }
                }
            }
        }
        if let (Some(period), Some(code), Some(net)) =
            (pos("period"), pos("code"), pos("net").filter(|&n| n > 0))
        {
            let mut index = Map::new();
            let key =
                |r: &Vec<String>, p: i64| (p, r[code].clone(), pos("dims").map(|d| r[d].clone()));
            for (i, r) in rows.iter().enumerate() {
                index.insert(key(r, r[period].parse()?), t.rows[i][net - 1]);
            }
            for (i, r) in rows.iter().enumerate() {
                let p = r[period].parse::<i64>()?;
                ensure!((190001..=999912).contains(&p), "月份无效");
                for (k, base) in [("yoy", p - 100), ("mom", month(serial(p) - 1))] {
                    if let Some(j) = pos(k).filter(|&j| j > 0) {
                        let old = *index.get(&key(r, base)).unwrap_or(&0);
                        t.rows[i][j - 1] = g.op("变动率", "rate", &[t.rows[i][net - 1], old]);
                    }
                }
            }
        }
    } else if title == "勾稽" {
        for cells in &mut t.rows {
            cells[3] = g.op("推算期末", "sum", &cells[..3]);
            cells[5] = g.op("差额", "sub", &[cells[4], cells[3]])
        }
    } else if title == "重分类明细" || a["tableKind"] == "reclass" {
        let status = pos("status").context("重分类缺少状态")?;
        let mut groups = Map::<String, Vec<usize>>::new();
        for (i, r) in rows.iter().enumerate() {
            if matches!(r[status].as_str(), "纳入" | "已纳入") {
                let k = ["period", "group", "dir", "target"]
                    .iter()
                    .filter_map(|k| pos(k).map(|j| r[j].as_str()))
                    .collect::<Vec<_>>()
                    .join(" ");
                groups.entry(k).or_default().push(i);
            }
        }
        for (k, items) in groups {
            let mut row = vec![0; t.headers.len()];
            for j in [pos("amount"), pos("vat")]
                .into_iter()
                .flatten()
                .filter(|&i| i > 0)
            {
                let deps = items
                    .iter()
                    .map(|&i| t.rows[i][j - 1])
                    .filter(|&id| g.0[id].value.is_some())
                    .collect::<Vec<_>>();
                if !deps.is_empty() {
                    row[j - 1] = g.op("小计", "sum", &deps);
                }
            }
            t.names.push(format!("小计 {k}"));
            t.rows.push(row);
        }
    }
    comparisons(g, &mut t, &meta, a)?;
    Ok(t)
}
#[cfg(test)]
pub fn legacy(a: &Value) -> Result<Vec<u8>> {
    snapshot(a, |_| Ok(()))
}
pub fn snapshot(a: &Value, progress: impl FnMut(usize) -> Result<()>) -> Result<Vec<u8>> {
    let mut g = Graph::default();
    g.input("缺少基准", "");
    let sheets = if let Some(cols) = a["columns"]
        .as_array()
        .filter(|_| a["income"].is_array() && a["balance"].is_array())
    {
        let mut sheets = Vec::new();
        for (key, title) in [("balance", "资产负债表"), ("income", "利润表")] {
            let mut headers = vec![String::from("项目")];
            let mut meta = vec![json!({"role":"item"})];
            let mut warnings = vec![];
            for col in cols {
                let period = strv(&col["coverage"]["label"]);
                let year = col["year"].as_i64().context("缺少报表年度")?;
                headers.push(format!("{year}年 · {period} · {}", strv(&col["version"])));
                meta.push(json!({"role":"amount","year":year,"period":period}));
                let field = if key == "balance" {
                    "balanceWarnings"
                } else {
                    "incomeWarnings"
                };
                for w in arr(col.get(field).unwrap_or(&col["warnings"])) {
                    warnings.push(format!("{year}年 {}", strv(w)));
                }
            }
            let mut rows = a[key].clone();
            for row in rows.as_array_mut().unwrap() {
                for v in row.as_array_mut().context("报表行无效")? {
                    if v.is_null() {
                        *v = json!("");
                    }
                }
            }
            sheets.push(table(&mut g,&json!({"title":title,"rows":rows,"headers":headers,"metadata":cols,"colMeta":meta,"note":format!("单位元 · {}",warnings.join("；"))}))?);
        }
        sheets
    } else if let Some(list) = a["tables"].as_array() {
        list.iter()
            .map(|t| table(&mut g, t))
            .collect::<Result<Vec<_>>>()?
    } else {
        vec![table(&mut g, a)?]
    };
    render(&g, &sheets, a, progress)
}
