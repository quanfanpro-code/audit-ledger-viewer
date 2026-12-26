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
        let body = expression(&n.op, &args);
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
        .set_column_width(1, 24)?;
    base.write_row(0, 0, ["来源 / 冻结的原口径", "基准值"])?;
    let mut line = 1;
    let mut count = 0;
    let head = Format::new()
        .set_bold()
        .set_font_color(0xffffff)
        .set_background_color(0x20476b)
        .set_text_wrap();
    for t in sheets {
        let rows = selected(&a["rowsSelected"], t.rows.len())?;
        let cols = selected(&a["colsSelected"], t.headers.len())?;
        ensure!(cols.len() < 16384, "超过 Excel 列数限制");
        let partial = rows.len() != t.rows.len() || cols.len() != t.headers.len();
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
            s.write_string(
                0,
                0,
                format!(
                    "{}{}{}",
                    t.note,
                    warning,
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
            let mut refs = Map::new();
            for (y, &i) in chunk.iter().enumerate() {
                for (x, &j) in cols.iter().enumerate() {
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
                                format!("'计算基准'!B{line}")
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
                s.write_string(y, 0, &t.names[i])?;
                for (x, &j) in cols.iter().enumerate() {
                    let id = t.rows[i][j];
                    if id == 0 {
                        continue;
                    }
                    let n = &g.0[id];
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
                        if !t.headers[j].ends_with("金额 / 指标") {
                            continue;
                        }
                        let letter = col(x as u16 + 1);
                        let mut sum = None;
                        for &(_, i) in &selected {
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
                            if selected.iter().any(|&(_, i)| g.0[t.rows[i][j]].unsafe_num) {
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
                        if !t.headers[j].ends_with("金额 / 指标") {
                            continue;
                        }
                        let values = chunk
                            .iter()
                            .filter(|&&i| {
                                FEES.iter()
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
                write(&mut base, y, 1, n, links)?;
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
fn table(g: &mut Graph, a: &Value) -> Result<Sheet> {
    let headers: Vec<String> = serde_json::from_value(a["headers"].clone())?;
    ensure!(!headers.is_empty(), "缺少表头");
    let title = strv(&a["title"]);
    let title = if title.is_empty() {
        "分析明细"
    } else {
        title
    };
    let balance = matches!(title, "科目余额表" | "辅助余额表");
    let monthly = title == "月间";
    let bs = title == "资产负债表";
    let report = bs
        || matches!(title, "利润表" | "业务活动表" | "收益及收益分配表")
        || a["forms"].is_object();
    ensure!(
        !monthly || headers.len() >= 2 && (headers[1] != "科目编码" || headers.len() == 14),
        "月间列数错误"
    );
    ensure!(
        title != "重分类明细" || headers.len() >= 12,
        "重分类列数错误"
    );
    ensure!(title != "勾稽" || headers.len() >= 7, "勾稽列数错误");
    let mut t = Sheet {
        first: headers[0].clone(),
        title: title.into(),
        note: a["note"].as_str().unwrap_or(title).into(),
        headers: headers[1..].to_vec(),
        ..Default::default()
    };
    let rows: Vec<Vec<String>> = serde_json::from_value(a["rows"].clone())?;
    let mut index = Map::new();
    for (i, row) in rows.iter().enumerate() {
        ensure!(row.len() == headers.len(), "第{}行列数不符", i + 1);
        t.names.push(row[0].clone());
        let mut cells = vec![];
        for (j, v) in row.iter().enumerate().skip(1) {
            let h = &headers[j];
            let clean = v.replace(',', "");
            let percent = clean.ends_with('%');
            let numeric = balance && crate::db::query::numeric(h)
                || report
                || monthly
                    && if headers.len() == 14 && headers[1] == "科目编码" {
                        matches!(j, 5..=8 | 10 | 12 | 13)
                    } else {
                        true
                    }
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
            } else if numeric {
                g.input(&row[0], &clean)
            } else {
                text(g, h, v)
            };
            cells.push(id)
        }
        if monthly && headers[1] == "科目编码" {
            index.insert((row[0].parse::<i64>()?, row[1].clone(), row[3].clone()), i);
        }
        t.rows.push(cells)
    }
    if balance || monthly && headers.get(1).is_some_and(|s| s == "科目编码") {
        let pos = |key: &str| t.headers.iter().position(|h| h == key);
        if let (Some(dir), Some(open), Some(dr), Some(cr), Some(end), Some(side)) = (
            pos(if balance { "期初方向" } else { "方向" }),
            pos(if balance {
                "期初余额"
            } else {
                "月初余额"
            }),
            pos("借方发生"),
            pos("贷方发生"),
            pos(if balance {
                "期末余额"
            } else {
                "月末余额"
            }),
            t.headers.iter().rposition(|h| h == "方向"),
        ) {
            let mut parents = Map::<usize, Vec<usize>>::new();
            if balance && title == "科目余额表" {
                let indices = t
                    .names
                    .iter()
                    .enumerate()
                    .map(|(i, s)| (s.as_str(), i))
                    .collect::<Map<_, _>>();
                for (k, &i) in &indices {
                    if let Some(p) = k
                        .char_indices()
                        .rev()
                        .find_map(|(j, _)| indices.get(&k[..j]))
                    {
                        parents.entry(*p).or_default().push(i)
                    }
                }
            }
            for (i, cells) in t.rows.iter().enumerate() {
                if let Some(children) = parents.get(&i) {
                    for j in [dr, cr] {
                        let ids = children.iter().map(|&n| t.rows[n][j]).collect();
                        bind(g, cells[j], "sum", ids)
                    }
                }
                let values = [open, dr, cr, end].map(|j| g.0[cells[j]].value);
                if let [Some(o), Some(d), Some(c), Some(e)] = values {
                    let signed = if rows[i][dir + 1] == "贷" { -o } else { o };
                    if (signed + d - c - if rows[i][side + 1] == "贷" { -e } else { e }).abs()
                        < 0.00005
                    {
                        let sign = if rows[i][dir + 1] == "贷" { "-" } else { "" };
                        let formula = format!("{sign}@0@+@1@-@2@");
                        for (j, op) in [
                            (end, format!("ABS({formula})")),
                            (
                                side,
                                format!(r#"IF({formula}=0,"平",IF({formula}>0,"借","贷"))"#),
                            ),
                        ] {
                            let n = &mut g.0[cells[j]];
                            n.op = op;
                            n.deps = vec![cells[open], cells[dr], cells[cr]];
                            n.unsafe_num |= [open, dr, cr]
                                .iter()
                                .any(|&j| crate::exporter::long(&rows[i][j + 1]));
                        }
                    }
                }
            }
        }
    }
    if report {
        for (j, h) in t.headers.iter().enumerate() {
            if h.ends_with("增减") || h.contains("变动率") {
                continue;
            }
            let mut ids = t
                .names
                .iter()
                .enumerate()
                .map(|(i, k)| (k.clone(), t.rows[i][j]))
                .collect::<Map<_, _>>();
            let info = arr(&a["metadata"]).get(j).unwrap_or(a);
            if let Some(inputs) = info["inputs"].as_object() {
                for (k, v) in inputs {
                    ids.entry(k.clone()).or_insert_with(|| g.input(k, strv(v)));
                }
            }
            let mut r = json!({"catalog":info["catalog"],"accounts":info["accounts"],"settings":info["settings"]});
            if a["metadata"].is_null() && a["forms"].is_object() {
                r["settings"] = json!({"forms":a["forms"]})
            }
            connect(g, &ids, &r, true)?;
        }
        if t.headers.last().is_some_and(|h| h.contains("变动率")) {
            let end = a["current"].as_u64().unwrap_or(1) as usize;
            for cells in &mut t.rows {
                let len = cells.len();
                ensure!(len >= 3 && end >= 1 && end <= len - 2, "比较列错误");
                let old = if bs {
                    cells[0]
                } else if len >= 6 {
                    cells[3]
                } else {
                    0
                };
                let x = cells[end - 1];
                let old = if !bs && a["comparable"] == false {
                    0
                } else {
                    old
                };
                cells[len - 2] = g.op("增减", "sub", &[x, old]);
                cells[len - 1] = g.op("变动率", "rate", &[x, old])
            }
        }
    } else if monthly {
        for (i, row) in rows.iter().enumerate() {
            if headers[1] == "科目编码" {
                let p = row[0].parse::<i64>()?;
                let ids = &t.rows[i];
                let net = g.op("净发生额", "sub", &[ids[5], ids[6]]);
                t.rows[i][7] = net;
                for (j, m) in [(11, p - 100), (12, month(serial(p) - 1))] {
                    let old = index
                        .get(&(m, row[1].clone(), row[3].clone()))
                        .map_or(0, |&k| t.rows[k][7]);
                    t.rows[i][j] = g.op("变动率", "rate", &[net, old])
                }
            } else {
                for ids in t.rows[i].chunks_exact_mut(3) {
                    ids[2] = g.op("净发生额", "sub", &ids[..2]);
                }
            }
        }
    } else if title == "勾稽" {
        for cells in &mut t.rows {
            cells[3] = g.op("推算期末", "sum", &cells[..3]);
            cells[5] = g.op("差额", "sub", &[cells[4], cells[3]])
        }
    } else if title == "重分类明细" {
        let mut groups = Map::<String, Vec<Id>>::new();
        for (i, r) in rows.iter().enumerate() {
            if r[11] == "纳入" {
                groups
                    .entry(format!("{} {} {} → {}", r[0], r[1], r[5], r[8]))
                    .or_default()
                    .push(t.rows[i][9])
            }
        }
        for (k, v) in groups {
            let mut row = vec![0; t.headers.len()];
            row[9] = g.op("小计", "sum", &v);
            t.names.push(format!("小计 {k}"));
            t.rows.push(row)
        }
    }
    Ok(t)
}
pub fn legacy(a: &Value) -> Result<Vec<u8>> {
    snapshot(a, |_| Ok(()))
}
pub fn snapshot(a: &Value, progress: impl FnMut(usize) -> Result<()>) -> Result<Vec<u8>> {
    let mut g = Graph::default();
    g.input("缺少基准", "");
    let sheets = if let Some(list) = a["tables"].as_array() {
        list.iter()
            .map(|t| table(&mut g, t))
            .collect::<Result<Vec<_>>>()?
    } else {
        vec![table(&mut g, a)?]
    };
    render(&g, &sheets, a, progress)
}
