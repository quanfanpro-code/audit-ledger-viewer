use super::*;

// 只传入报表项目名。方向、列示和汇总方式一律从当前制度取，不能由导入端改写。
#[derive(Deserialize)]
pub struct Choice {
    year: i64,
    version: String,
    code: String,
    item: String,
}

#[derive(Serialize, PartialEq)]
pub struct Review {
    year: i64,
    version: String,
    items: Vec<String>,
    rows: Vec<ReviewRow>,
}

#[derive(Serialize, PartialEq)]
struct ReviewRow {
    code: String,
    name: String,
    item: String,
    reason: &'static str,
    options: Vec<String>,
}

// 只核对主账末级。旧账中仍保留的父科目可补全本批凭证的名称。
// 先读序时账，再以余额表名称为准，与余额查询取名次序一致。
pub fn review(c: &Connection) -> Result<Vec<Review>> {
    let mut result = vec![];
    let mut years =
        c.prepare("SELECT DISTINCT p/100 FROM scope WHERE k IN ('B','J') ORDER BY 1")?;
    let mut stmt=c.prepare("SELECT code,name,0 AS priority,p FROM flows WHERE p BETWEEN ?1 AND ?2 AND rawp NOT IN (SELECT rawp FROM scope WHERE k='J')
    UNION ALL SELECT code,name,1,p FROM stage WHERE k='J' AND p BETWEEN ?1 AND ?2 GROUP BY p,code
    UNION ALL SELECT code,name,2,p FROM entries WHERE k='B' AND p BETWEEN ?1 AND ?2 AND (rawp,firstp) NOT IN (SELECT rawp,firstp FROM scope WHERE k='B')
    UNION ALL SELECT code,name,3,p FROM stage WHERE k='B' AND p BETWEEN ?1 AND ?2
    ORDER BY 1,3,4")?;
    for y in years.query_map([], |r| r.get::<_, i64>(0))? {
        let year = y?;
        let saved = db::setting(c, &format!("制度:{year}"))?;
        let v = version_for(year, &saved);
        if validate(v, year).is_err() {
            result.push(Review {
                year,
                version: v.into(),
                items: vec![],
                rows: vec![],
            });
            continue;
        }
        let cat = catalog(v);
        let mut cfg = config(c, year, v)?;
        let mut names = BTreeMap::<String, String>::new();
        let mut source = stmt.query([year * 100 + 1, year * 100 + 99])?;
        while let Some(r) = source.next()? {
            let name = names.entry(r.get(0)?).or_default();
            if name.is_empty() || r.get::<_, i64>(2)? >= 2 {
                *name = r.get(1)?;
            }
        }
        let mut parents = Vec::<(String, String)>::new();
        let mut iter = names.into_iter().peekable();
        let mut rows = vec![];
        while let Some((code, label)) = iter.next() {
            while parents.last().is_some_and(|(k, _)| !code.starts_with(k)) {
                parents.pop();
            }
            if iter.peek().is_some_and(|(k, _)| k.starts_with(&code)) {
                parents.push((code, label));
                continue;
            }
            let name = parents
                .iter()
                .map(|(_, n)| n.as_str())
                .chain([label.as_str()])
                .collect::<Vec<_>>()
                .join("/");
            cfg.check_name(&code, &name);
            let (rule, inferred) = resolve(&cat, &cfg, v, &code, &name);
            let mut options = vec![];
            let reason = match &rule {
                Some(r) if r.kind == "取消" => "已取消映射",
                Some(_) if inferred => "按编码推断，请复核",
                Some(_)
                    if !cfg.maps.contains_key(&code)
                        && matches!(root(&name), "合同履约成本" | "合同履约成本减值准备") =>
                {
                    options = vec!["存货".into(), "其他非流动资产".into()];
                    "默认存货。初始摊销期限超过一年或一个正常营业周期的，改选其他非流动资产"
                }
                Some(_) => continue,
                None if allowance(&name) => {
                    options = cat
                        .iter()
                        .filter(|(_, r)| r.kind == "资产")
                        .map(|(k, _)| k.clone())
                        .collect();
                    "坏账准备归属不明，请指定抵减的资产"
                }
                None => "未映射",
            };
            let item = rule
                .filter(|r| r.kind != "取消")
                .map(|r| r.item)
                .unwrap_or_default();
            rows.push(ReviewRow {
                code,
                name,
                item,
                options,
                reason,
            });
        }
        if !rows.is_empty() {
            rows.sort_by_key(|r| !r.item.is_empty());
            result.push(Review {
                year,
                version: v.into(),
                items: cat.keys().cloned().collect(),
                rows,
            });
        }
    }
    Ok(result)
}

pub(super) fn checked_rule(cat: &Catalog, name: &str, item: &str) -> Result<Rule> {
    let rule = cat.get(item).context("报表项目不适用于当前制度")?;
    ensure!(
        !allowance(name) || rule.kind == "资产",
        "坏账准备只能抵减资产"
    );
    ensure!(
        !matches!(root(name), "合同履约成本" | "合同履约成本减值准备")
            || matches!(item, "存货" | "其他非流动资产"),
        "合同履约成本只能归存货或其他非流动资产"
    );
    Ok(rule.clone())
}
pub fn save(
    c: &Connection,
    preview: &[Review],
    choices: &[Choice],
    defer: bool,
    only_new: bool,
) -> Result<usize> {
    let current = review(c)?;
    ensure!(
        only_new || current == preview,
        "报表制度或映射已变化，请重新试算"
    );
    let shown = preview
        .iter()
        .flat_map(|g| {
            g.rows
                .iter()
                .map(move |r| ((g.year, g.version.as_str(), r.code.as_str()), r))
        })
        .collect::<BTreeMap<_, _>>();
    let mut selected = BTreeMap::new();
    for e in choices {
        let key = (e.year, e.version.as_str(), e.code.as_str());
        let row = shown.get(&key).context("科目不在本批待确认范围内")?;
        ensure!(selected.insert(key, e).is_none(), "同一科目重复指定");
        ensure!(
            row.options.is_empty() || row.options.contains(&e.item),
            "请选择对应的报表项目"
        );
    }
    let mut pending = 0;
    for group in current {
        let y = group.year;
        let v = &group.version;
        if group.rows.is_empty() {
            continue;
        }
        let cat = catalog(v);
        let mut cfg = config(c, y, v)?;
        let mut changed = false;
        for row in &group.rows {
            cfg.check_name(&row.code, &row.name);
            let key = (y, v.as_str(), row.code.as_str());
            if let Some(e) = selected.get(&key) {
                ensure!(shown.get(&key) == Some(&row), "科目范围已改变，请重新试算");
                let rule = checked_rule(&cat, &row.name, &e.item)?;
                cfg.maps.insert(e.code.clone(), rule.clone());
                cfg.map_names.insert(e.code.clone(), row.name.clone());
                changed = true;
            } else if row.item.is_empty()
                && !cfg.maps.get(&row.code).is_some_and(|r| r.kind != "取消")
            {
                pending += 1;
            }
        }
        if changed {
            db::put(c, &format!("表样:{v}:{y}"), &serde_json::to_string(&cfg)?)?;
        }
    }
    ensure!(
        pending == 0 || defer,
        "还有 {pending} 个科目未映射，请先指定报表项目或选择稍后处理"
    );
    Ok(pending)
}
