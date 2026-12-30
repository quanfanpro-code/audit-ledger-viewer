use super::*;
use crate::db::{balance, query::Query};
pub type Aliases = Map<String, (String, String)>;
fn identity(y: i64, d: &str) -> Option<Value> {
    let mut result = None;
    for part in crate::importer::dims::parts(d) {
        let part = crate::importer::dims::decode(part);
        let Some((kind, obj)) = part.split_once(':') else {
            continue;
        };
        if !["客户", "供应商", "往来", "客商", "单位"]
            .iter()
            .any(|w| kind.contains(w))
        {
            continue;
        }
        let (code, name) = obj
            .split_once(' ')
            .or_else(|| obj.split_once(['|', '_', '-']))
            .filter(|(s, _)| s.is_ascii() && !s.is_empty())
            .unwrap_or(("", obj));
        if result.is_some() {
            return None;
        }
        result = Some(
            json!({"year":y,"type":kind,"code":code,"name":name.trim(),"raw":part,"key":format!("{y}:{part}")}),
        );
    }
    result
}
fn clean(s: &str) -> String {
    let s = s.replace([' ', '　', '（', '）', '(', ')'], "");
    for end in [
        "股份有限公司",
        "有限责任公司",
        "有限公司",
        "股份公司",
        "公司",
    ] {
        if let Some(x) = s.strip_suffix(end) {
            return x.into();
        }
    }
    s
}
pub fn directory(c: &Connection) -> Result<Value> {
    let mut all = Map::new();
    let mut keys = Map::<String, Vec<String>>::new();
    for r in sets(c, "SELECT DISTINCT p/100,dims FROM entries WHERE dims!=''")? {
        if let Some(x) = identity(r[0].parse()?, &r[1]) {
            let key = strv(&x["key"]).to_owned();
            if all.contains_key(&key) {
                continue;
            }
            let k = strv(&x["type"]);
            for (tag, val) in [
                ("编码", strv(&x["code"]).to_owned()),
                ("名称", clean(strv(&x["name"]))),
            ] {
                if !val.is_empty() {
                    keys.entry(format!("{k}{tag}{val}"))
                        .or_default()
                        .push(key.clone())
                }
            }
            all.insert(key, x);
        }
    }
    // 名称较长时也找出仅有一字增、删、改的候选，最终仍须人工确认。
    let mut near = Map::<String, Vec<String>>::new();
    for (key, x) in &all {
        let name = clean(strv(&x["name"]));
        let k = strv(&x["type"]);
        let chars = name.chars().collect::<Vec<_>>();
        if (7..=80).contains(&chars.len()) {
            near.entry(format!("{k}:{name}"))
                .or_default()
                .push(key.clone());
            for (j, _) in chars.iter().enumerate() {
                let mut shorter = chars.clone();
                shorter.remove(j);
                near.entry(format!("{k}:{}", shorter.into_iter().collect::<String>()))
                    .or_default()
                    .push(key.clone());
            }
        }
    }
    let mut candidates = Set::new();
    for group in keys.values().chain(near.values()) {
        if group
            .iter()
            .map(|s| strv(&all[s]["name"]))
            .collect::<Set<_>>()
            .len()
            > 1
        {
            candidates.extend(group.iter().cloned())
        }
    }
    Ok(json!({"objects":all.values().collect::<Vec<_>>(),"candidates":candidates}))
}
pub fn validate(
    objects: &[impl std::borrow::Borrow<Value>],
    rows: &[Value],
    book: &str,
) -> Result<Aliases> {
    let mut result = Aliases::new();
    let mut labels = Map::new();
    for row in rows {
        ensure!(
            strv(&row["book"]).is_empty() || row["book"] == book,
            "原账套不符"
        );
        let name = strv(&row["name"]);
        let code = strv(&row["code"]);
        let id = strv(&row["id"]);
        let label = strv(&row["label"]);
        ensure!(
            (!name.is_empty() || !code.is_empty()) && !id.is_empty() && !label.is_empty(),
            "缺少原对象、统一对象编号或统一名称"
        );
        let found = objects
            .iter()
            .map(std::borrow::Borrow::borrow)
            .filter(|r| {
                (row["year"].as_i64().unwrap_or(0) == 0 || row["year"] == r["year"])
                    && (strv(&row["type"]).is_empty() || row["type"] == r["type"])
                    && (code.is_empty() || r["code"] == code)
                    && (name.is_empty() || r["name"] == name)
            })
            .collect::<Vec<_>>();
        ensure!(
            !found.is_empty()
                && found
                    .iter()
                    .map(|r| (strv(&r["type"]), strv(&r["code"]), strv(&r["name"])))
                    .collect::<Set<_>>()
                    .len()
                    == 1,
            "{code} {name} 未匹配或存在多个候选，请补全类别、编码和年度"
        );
        ensure!(
            labels.insert(id, label).is_none_or(|s| s == label),
            "统一对象编号对应多个名称"
        );
        for r in found {
            ensure!(
                result
                    .insert(strv(&r["key"]).into(), (id.into(), label.into()))
                    .is_none(),
                "同一来源重复归并"
            )
        }
    }
    Ok(result)
}
pub fn import(c: &Connection) -> Result<Value> {
    let Some(path) = rfd::FileDialog::new()
        .add_filter("客商对照", &["xlsx", "xls", "csv"])
        .pick_file()
    else {
        return Ok(Value::Null);
    };
    read_mapping(c, &path)
}
pub(super) fn read_mapping(c: &Connection, path: &std::path::Path) -> Result<Value> {
    let sheets = crate::importer::read::read(path)?;
    let rows = &sheets.first().context("空对照表")?.rows;
    let h = rows.first().context("缺少表头")?;
    let mut data = vec![];
    for r in &rows[1..] {
        if r.iter().all(|s| s.trim().is_empty()) {
            continue;
        }
        let field = |s: &str| {
            h.iter()
                .position(|v| v.trim() == s)
                .and_then(|i| r.get(i))
                .map(|s| s.trim())
                .unwrap_or("")
        };
        let year = field("适用年度");
        ensure!(
            year.is_empty() || year.len() == 4 && year.parse::<i64>().is_ok_and(|n| n >= 1900),
            "适用年度应为四位年份"
        );
        data.push(json!({"book":field("原账套"),"type":field("辅助类别"),"name":field("原名称"),"code":field("原编码"),"id":field("统一对象编号"),"label":field("统一名称"),"year":if year.is_empty(){0}else{year.parse::<i64>().context("适用年度应为四位数字")?}}))
    }
    ensure!(!data.is_empty(), "没有可导入记录");
    let d = directory(c)?;
    validate(arr(&d["objects"]), &data, &db::setting(c, "账簿")?)?;
    Ok(json!(data))
}
pub(super) fn revenue(r: &Value) -> Option<&str> {
    if arr(&r["missingIncome"]).iter().any(|k| k == "营业收入") {
        return None;
    }
    arr(&r["income"])
        .iter()
        .find(|v| v[0] == "营业收入")
        .map(|v| strv(&v[1]))
        .filter(|v| !v.is_empty())
}

pub fn collect(
    c: &Connection,
    f: &mut Frame,
    g: &mut Graph,
    r: &Value,
    from: i64,
    to: i64,
    aliases: &Aliases,
    a: &Value,
) -> Result<()> {
    let supplier = a["supplier"] == true;
    for v in f.parties.values_mut() {
        v[0] = 0;
    }
    // 其他应收、其他应付中可能同时挂客户和供应商，明确的相反类型不进本榜。
    let party = |d: &str| {
        identity(from / 100, d)
            .filter(|x| !strv(&x["type"]).contains(if supplier { "客户" } else { "供应商" }))
    };
    let mut add = |d: &str,
                   code: &str,
                   col: usize,
                   n: i64,
                   allocated: bool,
                   (from, to): (i64, i64)| {
        let Some(x) = party(d) else {
            return;
        };
        let original = strv(&x["raw"]);
        let key = strv(&x["key"]);
        let (id, label) = match aliases.get(key) {
            Some((id, name)) => (format!("统一:{id}"), format!("{name} [{id}]")),
            None => (
                format!("原:{original}"),
                format!("{original} [原:{original}]"),
            ),
        };
        f.labels.insert(id.clone(), label.clone());
        let slot = &mut f.parties.entry(id).or_default()[col];
        let i = g.input(&label, &money(n));
        let mut source = json!({"from":from,"to":to,"item":label,"name":original,"code":code,"aux":if allocated{""}else{original},"why":if allocated{"拆分收入，联查原收入科目"}else{"原挂辅助"},"amount":money(n)});
        if !allocated && original.contains(['；', '\u{e000}']) {
            if let Some((k, v)) = original.split_once(':') {
                source["dimFilters"] = json!([[k, v]]);
            }
        }
        g.0[i].sources.push(source);
        if *slot != 0 {
            *slot = g.op(&label, "sum", &[*slot, i])
        } else {
            *slot = i
        }
    };
    let q = Query {
        from,
        to,
        full: true,
        level: usize::MAX,
        ..Default::default()
    };
    let mut sums = Map::<(String, String), i64>::new();
    for row in balance::build(c, &q, true)?.rows {
        if reports::allowance(strv(&r["names"][&row[0]])) {
            continue;
        }
        let item = strv(&r["accounts"][&row[0]]["item"]);
        if !(if supplier {
            matches!(item, "应付账款" | "预付款项" | "其他应付款")
        } else {
            matches!(item, "应收账款" | "预收账款" | "其他应收款" | "合同负债")
        }) {
            continue;
        }
        if let Some(n) = reports::signed(&row, 8)? {
            if row[13].contains(balance::SOURCE) {
                f.info.insert(balance::NOTICE.into());
            }
            *sums.entry((row[3].clone(), row[0].clone())).or_default() +=
                if supplier { -n } else { n }
        }
        for (i, j) in [(6, 1), (7, 2)] {
            if !row[i].is_empty() {
                add(
                    &row[3],
                    &row[0],
                    j,
                    reports::val(&row[i])?,
                    false,
                    (from, to),
                )
            }
        }
    }
    for ((d, code), n) in sums {
        add(&d, &code, 0, n, false, (from, to))
    }
    if supplier {
        return Ok(());
    }
    let Some(revenue) = revenue(r) else {
        return Ok(());
    };
    let end = if to % 100 == 12 { to + 87 } else { to };
    let mut missing = false;
    let mut assigned = 0i128;
    let mut sales = Map::new();
    for entry in arr(&r["trace"]).iter().filter(|x| x[0] == "营业收入") {
        let (start, stop, sign) = trace_scope(r, entry, from, to);
        for p in start..=stop {
            sales.insert((strv(&entry[1]), p), (-sign, (start, stop)));
        }
    }
    let mut st=c.prepare("SELECT e.id,e.code,e.dims,ifnull(cr,0)-ifnull(dr,0)+ifnull(z.amt,0),e.v,e.p FROM entries e LEFT JOIN closing z ON z.id=e.id WHERE e.k='J' AND p BETWEEN ? AND ?")?;
    let mut alloc=c.prepare("SELECT e.dims,CASE WHEN x.i=?1 THEN -x.a ELSE -x.b END FROM allocation x JOIN entries e ON e.id=CASE WHEN x.i=?1 THEN x.j ELSE x.i END WHERE x.v=?2 AND (x.i=?1 OR x.j=?1) AND x.i!=x.j AND x.why NOT LIKE '%待核%'")?;
    let mut rows = st.query([from, end])?;
    while let Some(row) = rows.next()? {
        let code: String = row.get(1)?;
        let n: i64 = row.get(3)?;
        let p = row.get::<_, i64>(5)?.min(to);
        let Some(&(sign, scope)) = sales.get(&(code.as_str(), p)) else {
            continue;
        };
        if n == 0 {
            continue;
        }
        let d: String = row.get(2)?;
        if party(&d).is_some() {
            assigned += i128::from(n) * i128::from(sign);
            add(&d, &code, 3, n * sign, false, scope);
            continue;
        }
        let mut matches = vec![];
        let mut pairs = alloc.query(rusqlite::params![
            row.get::<_, i64>(0)?,
            row.get::<_, String>(4)?
        ])?;
        while let Some(pair) = pairs.next()? {
            let d: String = pair.get(0)?;
            if party(&d).is_some() {
                matches.push((d, pair.get::<_, i64>(1)?))
            }
        }
        if matches.iter().map(|x| x.1).sum::<i64>() == n {
            for (d, n) in matches {
                assigned += i128::from(n) * i128::from(sign);
                add(&d, &code, 3, n * sign, true, scope)
            }
        } else {
            missing = true
        }
    }
    let total = reports::val(revenue)?;
    if missing || assigned != i128::from(total) {
        let delta = i64::try_from(i128::from(total) - assigned).context("客户收入差额超限")?;
        f.warnings.insert(format!("{from}至{to}部分收入缺少客户归属依据，占比按已归属收入计算，营业收入与已归属收入相差 {} 元",money(delta)));
    }
    Ok(())
}
