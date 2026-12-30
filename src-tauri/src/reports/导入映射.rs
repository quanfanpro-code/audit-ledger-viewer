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
        let branches = balance::parents(names.keys().map(String::as_str));
        let mut rows = vec![];
        for (code, label) in &names {
            if branches.contains(code.as_str()) {
                continue;
            }
            let name = balance::ancestors(code)
                .filter_map(|s| names.get(s).map(String::as_str))
                .chain([label.as_str()])
                .collect::<Vec<_>>()
                .join("/");
            let code = code.clone();
            cfg.check_name(&code, &name);
            let (mut rule, inferred) = resolve(&cat, &cfg, v, &code, &name);
            let mut advice = None;
            if v.starts_with("一般企业")
                && !cfg.maps.contains_key(&code)
                && !name.contains(balance::NAME_CONFLICT)
            {
                match root(&name) {
                    "服务成本" | "待处理财产损溢" if rule.is_none() => {
                        // 期初和期末均明确为零且发生已结清的成本不需要人工指定余额去向。
                        if c.prepare_cached("SELECT count(*)>0 AND count(*)=sum(CASE WHEN opening=0 AND closing=0
                            AND dr=cr THEN 1 ELSE 0 END) FROM stage WHERE k='B' AND code=?1 AND p/100=?2")?
                            .query_row(rusqlite::params![code,year], |r|r.get::<_,bool>(0))? { continue; }
                        advice = Some("暂列待分配资产，请按实际性质指定项目");
                    }
                    "内部往来" => {
                        let n = c.prepare_cached("SELECT closing FROM stage WHERE k='B' AND code=?1 AND p/100=?2 ORDER BY p DESC LIMIT 1")?
                            .query_map(rusqlite::params![code,year], |r|r.get::<_,Option<i64>>(0))?.next().transpose()?.flatten();
                        if let Some(n) = n {
                            if n == 0 {
                                continue;
                            }
                            rule = cat
                                .get(if n < 0 {
                                    "其他应付款"
                                } else {
                                    "其他应收款"
                                })
                                .cloned();
                        }
                        advice = Some("按对象余额方向建议，借方其他应收款、贷方其他应付款");
                    }
                    "研发支出" if code == "5301" && !name.contains("费用化") => {
                        let direct = c.query_row("SELECT EXISTS(SELECT 1 FROM stage j JOIN stage e ON e.v=j.v AND e.k='J'
                            WHERE j.k='J' AND j.p/100=?1 AND j.code=?2 AND ifnull(j.cr,0)<>0 AND (e.code='4103' OR e.name='本年利润'))",
                            rusqlite::params![year,code],|r|r.get::<_,bool>(0))?;
                        if !direct {
                            rule = cat.get("开发支出").cloned();
                            advice = Some(
                                "研发余额建议开发支出，复核资本化条件，已转入损益的金额不重复列支",
                            );
                        }
                    }
                    _ => {}
                }
            }
            let mut options = vec![];
            let reason = match &rule {
                _ if advice.is_some() => advice.unwrap(),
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
    _defer: bool,
    only_new: bool,
) -> Result<usize> {
    if choices.is_empty() {
        return Ok(preview
            .iter()
            .flat_map(|g| &g.rows)
            .filter(|r| r.item.is_empty() && r.reason != "已取消映射")
            .count());
    }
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
    Ok(pending)
}
