use super::*;
#[derive(Default, Serialize, serde::Deserialize)]
pub struct Sheet {
    pub title: String,
    pub base: String,
    pub ratios: Vec<usize>,
    pub changes: Vec<Option<usize>>,
    pub details: Vec<usize>,
    pub first: String,
    pub headers: Vec<String>,
    pub columns: Vec<usize>,
    pub categories: Vec<String>,
    pub base_start: Option<usize>,
    pub roles: Vec<String>,
    pub names: Vec<String>,
    pub rows: Vec<Vec<Id>>,
    pub hits: Map<String, String>,
    pub note: String,
}
#[derive(Serialize, serde::Deserialize)]
pub struct Suite {
    pub periods: Vec<Period>,
    pub graph: Graph,
    pub sheets: Vec<Sheet>,
    pub options: Value,
}
pub(super) fn coverage(c: &Connection) -> Result<(Set<i64>, Coverage)> {
    let mut months = Set::new();
    let mut coverage = Coverage::default();
    // 用主账和辅助表的起止期间确定资料范围，不把累计数算作逐月凭证。
    for r in sets(
        c,
        &format!(
            "SELECT DISTINCT start,p FROM ({}) WHERE p>0",
            db::balance::BALANCE_PERIODS
        ),
    )? {
        months.insert(r[0].parse()?);
        months.insert(r[1].parse()?);
    }
    // 累计表只证明截至该期有数据，不能替缺失月份补出分月发生额。
    for r in sets(c, "SELECT p,length(rawp)<>4 AND coalesce(dr,cr) IS NOT NULL,1 FROM flows WHERE p>0 UNION SELECT p,firstp=p AND (dr IS NOT NULL OR cr IS NOT NULL),0 FROM entries WHERE k='B' AND cover>=0 AND p>0 UNION SELECT p+1,1,0 FROM entries WHERE k='B' AND p%100=12 AND cover>=0 AND (cover>p OR included!='[]')")? {
        let p = r[0].parse()?;
        months.insert(p);
        if r[1] == "1" {
            coverage.flows.insert(p);
            if r[2]=="1" {coverage.journal.insert(p);}
        }
 }
    for r in sets(c,"SELECT DISTINCT firstp,p FROM entries WHERE k='B' AND firstp>0 AND firstp<p AND p%100<=12 AND cover>=0 AND coalesce(dr,cr) IS NOT NULL")?{
        coverage.ranges.insert((r[0].parse()?,r[1].parse()?));
    }
    Ok((months, coverage))
}
// 总览补充指标仅返回节点和数值，保留原分析表的行序及导出公式。
pub(super) fn chart_metric(g: &mut Graph, fs: &[Frame], ps: &[Period], kind: usize) -> Value {
    Value::Array(
        fs.iter()
            .zip(ps)
            .map(|(f, p)| {
                let id = match kind {
                    3 => g.op("营业利润率", "ratio", &[f.id("营业利润"), f.id("营业收入")]),
                    4 if f.plain => {
                        let id = g.op(
                            "现金比率",
                            "ratio",
                            &[f.id("货币资金"), f.id("流动负债合计")],
                        );
                        g.0[id].percent = false;
                        id
                    }
                    6 => {
                        let prior = p.prior.filter(|&i| {
                            fs[i].meaning.get("营业利润") == f.meaning.get("营业利润")
                        });
                        g.op(
                            "营业利润增长率",
                            "rate",
                            &[f.id("营业利润"), prior.map_or(0, |i| fs[i].id("营业利润"))],
                        )
                    }
                    _ => 0,
                };
                json!([id, g.0[id].value])
            })
            .collect(),
    )
}

impl Suite {
    pub(crate) fn valid(&self) -> bool {
        let n = self.graph.0.len();
        !self.sheets.is_empty()
            && !self.periods.is_empty()
            && self.periods.iter().all(|p| {
                [p.prior, p.point_prior]
                    .into_iter()
                    .flatten()
                    .all(|i| i < self.periods.len())
            })
            && self.sheets.iter().all(|s| {
                let width = s.columns.len();
                s.names.len() == s.rows.len()
                    && s.roles.len() == width
                    && s.headers.len() == width
                    && s.rows
                        .iter()
                        .all(|r| r.len() == width && r.iter().all(|i| *i < n))
            })
            && self.graph.0.iter().all(|v| v.deps.iter().all(|x| *x < n))
    }
    #[cfg(test)]
    pub fn build(c: &mut Connection, a: &Value) -> Result<Self> {
        Self::build_cached(c, a, &mut ReportCache::new())
    }

    pub(crate) fn build_cached(
        c: &mut Connection,
        a: &Value,
        cache: &mut ReportCache,
    ) -> Result<Self> {
        let align = group_accounts(a)?;
        let mut options = json!({});
        let mut aliases = Map::new();
        if a["kind"] == 7 || a["batch"] == true {
            options = parties::directory(c)?;
            let (valid, invalid) = resolved_aliases(
                arr(&options["objects"]),
                arr(&a["aliases"]),
                &db::setting(c, "账簿")?,
            );
            aliases = valid;
            if !invalid.is_empty() {
                options["aliasWarning"] = json!(format!(
                    "客商合并规则第 {invalid:?} 条来源缺失或冲突，已停用"
                ));
            }
        }
        let (months, coverage) = coverage(c)?;
        let mut ps = periods_with_ranges(a, &months, &coverage)?;
        let mut g = Graph::default();
        g.blank("不适用", State::不适用, "该制度或比较期间不适用");
        let mut frames = vec![];
        let mut labels = BusinessLabels::default();
        let reclass = a["reclass"].as_bool();
        let run = |db: &mut Connection, from: i64, to: i64| {
            reports::run(
                db,
                &json!({"from":from,"to":to,"reclass":reclass,"readOnly":true}),
            )
        };
        // 只并行预取缺失区间，跨年区间由 frame 按年度拆开后走同一缓存。
        let missing = ps
            .iter()
            .map(|p| (p.from, p.to))
            .filter(|&(f, t)| {
                f / 100 == t / 100 && !cache.iter().any(|(k, _)| *k == (f, t, reclass))
            })
            .collect::<Set<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let mut prefetched = db::resources::parallel_read(c, &missing, |db, part| {
            part.iter()
                .map(|&(f, t)| Ok(((f, t), run(db, f, t)?)))
                .collect::<Result<Vec<_>>>()
        })?
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .collect::<Map<_, _>>();
        let mut report = |db: &mut Connection, from, to| {
            cached(cache, (from, to, reclass), || {
                match prefetched.remove(&(from, to)) {
                    Some(value) => Ok(value),
                    None => run(db, from, to),
                }
            })
        };
        for p in &mut ps {
            let mut f = frame(&mut labels, c, &mut g, p, a, &align, &aliases, &mut report)?;
            if months
                .range(p.from..=if p.to % 100 == 12 { p.to + 87 } else { p.to })
                .next()
                .is_none()
            {
                f.ids.clear();
                f.parties.clear();
            }
            frames.push(f)
        }
        let kind = a["kind"].as_u64().unwrap_or(0) as usize;
        ensure!(kind < 10, "分析类别错误");
        let mut sheets = vec![];
        for i in 0..10 {
            if i == 0 && a["batch"] == true && a["exportScope"] == "整表" {
                let (active, base, _) = structure(&frames, &ps, a)?;
                let latest = ps.iter().enumerate().max_by_key(|(_, p)| p.to).unwrap().0;
                for (category, _) in categories(&frames[latest].version) {
                    let mut args = a.clone();
                    args["structureCategory"] = json!(category);
                    args["structureBase"] = if category == active {
                        json!(base)
                    } else {
                        Value::Null
                    };
                    args["bases"] = Value::Null;
                    sheets.push(project(&mut g, &frames, &ps, 0, &args)?);
                }
            } else if i == kind || a["batch"] == true {
                sheets.push(project(&mut g, &frames, &ps, i, a)?)
            }
        }
        if let Some(msg) = options["aliasWarning"].as_str() {
            for sheet in &mut sheets {
                sheet.note.push_str(msg);
            }
        }
        if kind == 0 || a["batch"] == true {
            let (cat, base, options_by_category) = structure(&frames, &ps, a)?;
            options["structure"] = json!({"category":cat,"base":base,"value":g.0[frames.last().unwrap().id(&base)].value,"values":frames.iter().map(|f|g.0[f.id(&base)].value).collect::<Vec<_>>(),"categories":options_by_category,"basis":"产品分析口径","showInactive":a["showInactive"]==true});
        }
        if a["batch"] != true && matches!(kind, 3 | 4 | 6) {
            options["chartMetric"] = chart_metric(&mut g, &frames, &ps, kind);
        }
        if a["batch"] != true && matches!(kind, 1 | 2) {
            let mut codes = Map::<_, Set<_>>::new();
            for f in &frames {
                for (label, members) in &f.detail_codes {
                    codes
                        .entry(label)
                        .or_default()
                        .extend(members.iter().cloned());
                }
            }
            options["detailCodes"] = json!(codes);
        }
        if kind == 9 {
            options["dupontWarnings"] = json!(frames
                .iter()
                .map(|f| if f.dupont_mismatch {
                    "杜邦勾稽差异，请复核"
                } else {
                    ""
                })
                .collect::<Vec<_>>());
            options["dupont"] = Value::Array(frames.iter().map(|f| f.dupont(&g)).collect());
        }
        if kind == 7 && a["batch"] != true {
            ranking_options(&mut g, &sheets[0], &ps, a, &mut options);
        }
        if kind == 1 {
            let amounts = |report: &Value| {
                ["营业收入", "营业成本"].map(|key| {
                    arr(&report["income"])
                        .iter()
                        .find(|r| r[0] == key)
                        .and_then(|r| strv(&r[1]).parse::<f64>().ok())
                })
            };
            let mut annual = vec![];
            let mut margins = Map::new();
            let mut monthly_margins = Map::new();
            let mut prior_scope = None;
            let years = ps
                .iter()
                .flat_map(|p| p.from / 100..=p.to / 100)
                .collect::<Set<_>>();
            for year in years {
                let mut detail = vec![];
                let mut metric = |period: i64, revenue: Option<f64>, cost: Option<f64>| {
                    let gross = revenue.zip(cost).map(|(x, y)| x - y);
                    let margin = gross.zip(revenue).and_then(|(x, y)| calc("ratio", &[x, y]));
                    let pp = margin
                        .zip(margins.get(&(period - 100)).copied())
                        .map(|(x, y): (f64, f64)| ((x - y) * 1e10).round() / 1e8);
                    if let Some(m) = margin {
                        margins.insert(period, m);
                    }
                    json!({"period":period,"revenue":revenue,"cost":cost,"gross":gross,"margin":margin,"marginPp":pp})
                };
                let mut ranges = Vec::<(i64, i64)>::new();
                let mut covered = months.range(year * 100 + 1..year * 100 + 100);
                let start = covered
                    .next()
                    .copied()
                    .unwrap_or(year * 100 + 1)
                    .min(year * 100 + 12);
                let end = covered
                    .next_back()
                    .copied()
                    .unwrap_or(start)
                    .min(year * 100 + 12);
                for m in 1..=12 {
                    let period = year * 100 + m;
                    if if strv(&a["mode"]).is_empty() {
                        !(start..=end).contains(&period)
                    } else {
                        !ps.iter().any(|p| (p.from..=p.to).contains(&period))
                    } {
                        continue;
                    }
                    if let Some((_, end)) = ranges.last_mut().filter(|(_, end)| *end + 1 == period)
                    {
                        *end = period;
                    } else {
                        ranges.push((period, period));
                    }
                    let mut row = if months.contains(&period)
                        || m == 12 && months.range(period + 1..=period + 87).next().is_some()
                    {
                        let mut p = coverage.period(period, period, false)?;
                        let f = frame(
                            &mut labels,
                            c,
                            &mut g,
                            &mut p,
                            &Value::Null,
                            &align,
                            &aliases,
                            &mut report,
                        )?;
                        let rev = f.id("营业收入");
                        let cost = f.id("营业成本");
                        let gross = if f.plain { f.id("毛利") } else { 0 };
                        let margin = if f.plain { f.id("毛利率") } else { 0 };
                        let mut pp = 0;
                        if p.ok && margin != 0 {
                            if let Some(&old) = monthly_margins.get(&(period - 100)) {
                                pp = g.op("毛利率变动", "pp", &[margin, old]);
                            }
                            monthly_margins.insert(period, margin);
                        }
                        json!({"period":period,"nodes":[rev,cost,gross,margin,pp],
                            "revenue":g.0[rev].value,"cost":g.0[cost].value,
                            "gross":g.0[gross].value,"margin":g.0[margin].value,
                            "marginPp":g.0[pp].value.map(|v|(v*1e8).round()/1e8)})
                    } else {
                        json!({"period":period,"revenue":null,"cost":null,"gross":null,"margin":null,"marginPp":null})
                    };
                    if m == 12 {
                        row["adjustments"] =
                            json!(months.range(period + 1..=period + 87).collect::<Vec<_>>());
                    }
                    detail.push(row);
                }
                let mut totals = [Some(0.); 2];
                let mut warnings = Vec::new();
                let mut coverage = Vec::new();
                for &(from, to) in &ranges {
                    let report = report(c, from, to)?;
                    for (sum, n) in totals.iter_mut().zip(amounts(&report)) {
                        *sum = sum.zip(n).map(|(x, y)| x + y);
                    }
                    warnings.extend_from_slice(arr(&report["warnings"]));
                    coverage.push(report["coverage"].clone());
                }
                let [rev, cost] = totals;
                let mut y = metric(year * 100, rev, cost);
                let scope = ranges
                    .iter()
                    .map(|(a, b)| (a % 100, b % 100))
                    .collect::<Vec<_>>();
                let complete = !coverage.is_empty() && coverage.iter().all(|p| p["ok"] == true);
                if !complete || prior_scope.as_ref() != Some(&scope) {
                    y["marginPp"] = Value::Null;
                }
                prior_scope = complete.then_some(scope);
                y["months"] = Value::Array(detail);
                y["year"] = json!(year);
                y["ranges"] = json!(ranges);
                y["coverage"] = if coverage.len() == 1 {
                    coverage.pop().unwrap()
                } else {
                    json!(coverage)
                };
                y["warnings"] = json!(warnings);
                annual.push(y);
            }
            options["annual"] = Value::Array(annual);
        }
        options["bases"] = json!(frames
            .iter()
            .flat_map(|f| f
                .bases
                .keys()
                .chain(f.ids.keys().filter(|k| k.starts_with("科目:"))))
            .collect::<Set<_>>());
        options["expenseBases"] = options["bases"].clone();
        if kind == 0 {
            options["bases"] =
                options["structure"]["categories"][strv(&options["structure"]["category"])].clone();
        }
        options["notices"] = json!(frames
            .iter()
            .zip(&ps)
            .map(|(f, p)| format!(
                "{} {}",
                p.label,
                f.info.iter().cloned().collect::<Vec<_>>().join("，")
            ))
            .collect::<Vec<_>>());
        Ok(Self {
            periods: ps,
            graph: g,
            sheets,
            options,
        })
    }
    pub fn data(&self) -> Value {
        let s = &self.sheets[0];
        let rows = s
            .rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|&id| {
                        let n = &self.graph.0[id];
                        json!([
                            id,
                            n.value,
                            n.percent,
                            n.reason,
                            if n.unsafe_num { n.raw.as_str() } else { "" },
                            n.state
                        ])
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        json!({"categories":s.categories,"baseStart":s.base_start,"roles":s.roles,"ratioCols":s.ratios,"changeCols":s.changes,"detailRows":s.details,"periods":self.periods,"columns":s.columns,"names":s.names,"rows":rows,"headers":s.headers,"hits":s.hits,"options":self.options,"note":s.note})
    }
    pub fn explain(&self, i: usize) -> Result<Value> {
        ensure!(i < self.graph.0.len(), "请刷新分析");
        let mut forms = vec![];
        let mut sources = vec![];
        self.graph
            .explain(i, &mut Set::new(), &mut forms, &mut sources);
        let mut seen = Set::new();
        sources.retain(|r| seen.insert(r.to_string()));
        Ok(json!({"forms":forms,"sources":sources}))
    }
}
fn categories(v: &str) -> [(&'static str, Vec<&'static str>); 5] {
    let industry = strv(&reports::VERSIONS[v][2]);
    let financial = matches!(industry, "银行" | "证券" | "保险");
    let sum = "负债和权益合计";
    let mut asset = vec!["资产合计"];
    let mut debt = vec!["负债合计"];
    if !financial {
        asset.extend(["流动资产合计", "非流动资产合计"]);
        debt.extend(["流动负债合计", "非流动负债合计"]);
    }
    debt.push(sum);
    let profit = match industry {
        "银行" => (
            "损益结构",
            vec![
                "利息净收入",
                "利息收入",
                "手续费及佣金收入",
                "手续费及佣金净收入",
            ],
        ),
        "证券" => (
            "损益结构",
            vec![
                "手续费及佣金净收入",
                "手续费及佣金收入",
                "利息收入",
                "利息净收入",
            ],
        ),
        "保险" if v.contains("旧") => ("损益结构", vec!["已赚保费", "保费收入"]),
        "保险" => ("损益结构", vec!["保险服务收入", "保险服务业绩"]),
        "民非" => ("业务活动结构", vec!["收入合计", "费用合计"]),
        "农集" => (
            "收益及收益分配结构",
            vec!["经营收入", "经营收益", "收益总额", "本年净收益"],
        ),
        _ => ("损益结构", vec!["营业收入"]),
    };
    [
        ("资产结构", asset),
        ("负债结构", debt),
        (
            if industry == "民非" {
                "净资产结构"
            } else {
                "权益结构"
            },
            vec!["权益合计", sum],
        ),
        ("资本结构", vec![sum]),
        profit,
    ]
}
fn structure(fs: &[Frame], ps: &[Period], a: &Value) -> Result<(String, String, Value)> {
    let last = ps
        .iter()
        .enumerate()
        .max_by_key(|(_, p)| p.to)
        .context("缺少比较期")?
        .0;
    let mut all = json!({});
    let cat = a["structureCategory"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("资产结构");
    let mut base = strv(&a["structureBase"]);
    if base.is_empty() && a["kind"].as_u64().unwrap_or(0) == 0 {
        base = arr(&a["bases"]).first().map(strv).unwrap_or("");
    }
    for (key, mut choices) in categories(&fs[last].version) {
        let first = choices[0];
        choices.retain(|s| {
            *s == first || *s == "负债和权益合计" || fs.iter().any(|f| f.ids.contains_key(*s))
        });
        all[key] = json!(choices);
    }
    let list = arr(&all[cat]);
    ensure!(!list.is_empty(), "该制度没有此结构类别");
    let base = if base.is_empty() {
        list.iter()
            .map(strv)
            .find(|k| fs.iter().any(|f| f.ids.contains_key(*k)))
            .unwrap_or(strv(&list[0]))
    } else {
        base
    };
    ensure!(
        list.iter().any(|s| s == base),
        "结构类别与主分母不匹配，请选用适用的报表合计"
    );
    Ok((cat.into(), base.into(), all))
}

// 固定名单按末期有效对象截取。每期独立排序仍引用主表的金额、占比和两期变动节点。
fn ranking_options(g: &mut Graph, t: &Sheet, ps: &[Period], a: &Value, options: &mut Value) {
    let independent = a["rankMode"] == "per_year";
    let balance = matches!(strv(&a["rank"]), "" | "余额");
    let mut fixed = vec![];
    let mut rankings = vec![];
    let last = t.columns.iter().position(|&j| j == ps.len() - 1).unwrap();
    let eligible = |v: Option<f64>| v.is_some_and(|x| if balance { x > 0. } else { x != 0. });
    let end_list = t
        .rows
        .iter()
        .enumerate()
        .filter_map(|(i, r)| eligible(g.0[r[last]].value).then_some(i))
        .take(10)
        .collect::<Vec<_>>();
    for (j, p) in ps.iter().enumerate() {
        let start = t.columns.iter().position(|&k| k == j).unwrap();
        let end = t.columns.iter().rposition(|&k| k == j).unwrap() + 1;
        let pct = start + if j == 0 { 1 } else { 3 };
        let valid = t.rows.iter().any(|r| g.0[r[pct]].value.is_some());
        let cr = |order: &[usize]| {
            [5, 10].map(|n| {
                if !valid || order.is_empty() {
                    return None;
                }
                Some(
                    order
                        .iter()
                        .take(n)
                        .filter_map(|&i| g.0[t.rows[i][pct]].value)
                        .sum::<f64>(),
                )
            })
        };
        fixed.push(cr(&end_list));
        if !independent {
            continue;
        }
        let amount = |i: usize| g.0[t.rows[i][start]].value;
        let mut order = (0..t.rows.len())
            .filter(|&i| amount(i).is_some())
            .collect::<Vec<_>>();
        order.sort_by(|&x, &y| amount(y).unwrap().total_cmp(&amount(x).unwrap()));
        let concentration = cr(&order);
        let mut names = vec![];
        let mut rows = vec![];
        let mut cumulative = 0;
        for i in order {
            let r = &t.rows[i];
            names.push(&t.names[i]);
            let share = r[pct];
            let sum = if g.0[share].value.is_some() {
                cumulative = if cumulative == 0 {
                    share
                } else {
                    g.op("占比累计", "sum", &[cumulative, share])
                };
                cumulative
            } else {
                0
            };
            let mut ids = vec![r[start], share, sum];
            ids.extend_from_slice(&r[pct + 2..end]);
            ids.extend(if j == 0 {
                [0, 0]
            } else {
                [r[start + 1], r[start + 2]]
            });
            rows.push(
                ids.into_iter()
                    .map(|id| json!([id, g.0[id].value]))
                    .collect::<Vec<_>>(),
            );
        }
        let mut headers = vec![strv(&a["rank"]), "占比", "累计占比"];
        if headers[0].is_empty() {
            headers[0] = "余额";
        }
        headers.extend(
            t.headers[pct + 2..end]
                .iter()
                .map(|h| h.split_whitespace().last().unwrap()),
        );
        headers.extend(["增减额", "变动率"]);
        rankings.push(json!({"period":p,"headers":headers,"names":names,"rows":rows,"concentration":concentration}));
    }
    options["concentration"] = json!(fixed);
    if independent {
        options["rankings"] = Value::Array(rankings);
    }
}

pub(super) fn project(
    g: &mut Graph,
    fs: &[Frame],
    ps: &[Period],
    kind: usize,
    a: &Value,
) -> Result<Sheet> {
    let plain = fs.iter().any(|f| f.plain);
    let (category, base, _) = if kind == 0 {
        structure(fs, ps, a)?
    } else {
        Default::default()
    };
    let mut keys: Vec<String> = vec![];
    let estimated = fs.iter().any(|f| f.info.contains(db::balance::NOTICE));
    let mut extra = if fs
        .iter()
        .any(|f| f.info.iter().any(|s| s.contains("已重分类")))
    {
        " 含重分类，未重算坏账准备。".to_string()
    } else if estimated {
        String::new()
    } else {
        " 原账余额。".to_string()
    };
    if estimated {
        extra += &format!(" 含{}的余额，请结合建账时点核实期初。", db::balance::SOURCE);
    }
    let notices = fs.iter().flat_map(|f| &f.warnings).collect::<Set<_>>();
    if !notices.is_empty() {
        let example = notices
            .iter()
            .find(|s| s.contains("利润表暂不出数"))
            .or_else(|| notices.first())
            .unwrap();
        extra += &format!(
            " 取数待核（{}项），{}。详见覆盖与取数说明。",
            notices.len(),
            example
        );
    }
    let mut groups = Map::new();
    let mut party = vec![];
    let rank = match strv(&a["rank"]) {
        "借方发生" => 1,
        "贷方发生" => 2,
        "销售收入" => 3,
        _ => 0,
    };
    let additional = [(1, "借方发生额"), (2, "贷方发生额"), (0, "往来余额")];
    let mut add = |names: &str| keys.extend(names.split_whitespace().map(str::to_owned));
    match kind{
 0|8=>{
    let mut indices=(0..fs.len()).collect::<Vec<_>>();
    indices.sort_by_key(|&i|std::cmp::Reverse(ps[i].to));
    for &i in &indices{
        let f=&fs[i];
        reports::merge_order(&mut keys,&f.order);
    }
    if kind==0{
        extra+=&format!(" {category}，产品分析口径，主分母为{base}。");
        if category=="资本结构" {keys=vec!["负债合计".into(),"权益合计".into(),"负债和权益合计".into()];}
        else{
            let group=match category.as_str(){"资产结构"=>"资产合计","负债结构"=>"负债合计","权益结构"|"净资产结构"=>"权益合计",_=>"营业收入"};
            keys.retain(|k|k!="平衡差额" && indices.iter().find_map(|&i|fs[i].bases.get(k)).is_some_and(|v|v==group)
                && (a["showInactive"]==true || fs.iter().any(|f|f.ids.get(k).is_some_and(|&id|g.0[id].state!=State::无业务))));
        }
    }
 },
 1=>{add("营业收入 营业成本");if plain{add("毛利 毛利率")}
 for k in fs.iter().flat_map(|f|&f.business).collect::<Set<_>>(){for n in ["收入","成本","毛利","毛利率"]{if plain||!n.starts_with("毛"){keys.push(format!("{k}·{n}"))}}}
 extra+=" 产品和项目各自列示已归属金额，不与科目明细相加。收入成本无法对应时毛利留空。"},
 2=>{
    for k in FEES {
        if !fs.iter().any(|f| f.id(k) != 0 && g.0[f.id(k)].state != State::无业务) {
            continue;
        }
        keys.push(k.into());
        groups.insert(k.into(), "期间费用合计".into());
        for d in fs.iter().flat_map(|f| &f.details).filter(|v| v.starts_with(k)).collect::<Set<_>>() {
            groups.insert(d.clone(), k.to_owned());
            keys.push(d.clone());
        }
    }
    keys.push("期间费用合计".into());
    groups.insert("期间费用合计".into(), "期间费用合计".into());
    keys.push("营业收入".into());
    extra+=" 一级及合计占期间费用合计，明细占所属一级。费用率以营业收入为基准。";
 },
 3=>{if plain{add("毛利率")}add("销售净利率 净资产收益率 总资产报酬率 总资产净利率 净利润 营业收入 利润总额 利息支出 平均总资产 平均所有者权益")},
 4=>{add("资产负债率");if plain{add("流动比率 速动比率")}add("利息保障倍数 负债合计 资产合计 流动资产合计 流动负债合计 存货 利润总额 利息支出")},
 5=>{if plain{add("应收账款周转率 应收账款周转天数 存货周转率 存货周转天数 应付账款周转率 应付账款周转天数")}add("总资产周转率 总资产周转天数 营业收入 营业成本 平均应收账款 平均存货 平均应付账款 平均总资产");extra+=" 周转天数按每月365/12天折算，缺月留空。应付账款按成本。"},
 6=>{add("营业收入 净利润 资产合计 权益合计");extra+=" 复合增长率按首末可比期间的实际年度间隔计算。"},
 7=>{
 if rank==3{extra+=" 销售收入占比的分母仅含可靠归属到客户的收入，不含未归属收入。"}
 if rank==0{extra+=" 余额按原账分户净额列示，集中度只计正向余额，反向余额不抵减分母、不列占比。"}
 else {extra+=" 发生额和销售收入按含红冲的实际净额计算占比。"}
 let labels=fs.iter().flat_map(|f|f.labels.clone()).collect::<Map<_,_>>();
 party=labels.keys().filter(|k|fs.iter().any(|f|f.parties.get(*k).is_some_and(|v|v[rank]!=0))).cloned().collect();
 let latest=fs.last().unwrap();
 let amount=|s:&String|latest.parties.get(s).and_then(|ids|g.0[ids[rank]].value).unwrap_or(f64::NEG_INFINITY);
 party.sort_by(|x,y|amount(y).total_cmp(&amount(x)));
 keys=party.iter().map(|k|labels[k].clone()).collect();
 extra+=&format!(" 按末期{}排序，累计沿用该顺序。",["余额","借方发生","贷方发生","销售收入"][rank]);
 },
 _=>add("净资产收益率 总资产净利率 权益乘数 销售净利率 总资产周转率 净利润 营业收入 平均总资产 平均所有者权益")
 }
    if kind == 6 {
        extra += " 首末非正、资料不全或间隔无效不计算。"
    }
    if !plain {
        extra += " 本制度不适用或无对应取数的指标省略或留空。"
    }
    let mut table = Sheet {
        title: if kind == 0 {
            category.clone()
        } else {
            TITLES[kind].into()
        },
        base: base.clone(),
        names: keys.clone(),
        note: format!(
            "单位元 · 变动率＝变动额÷|上期数| · 比例差为百分点 · 缺数标注缺依据，零分母无法计算。{extra}"
        ),
        ..Default::default()
    };
    table.base_start = match kind {
        3 => keys.iter().position(|k| k == "净利润"),
        4 => keys.iter().position(|k| k == "负债合计"),
        5 => keys.iter().position(|k| k == "营业收入"),
        _ => None,
    };
    if kind == 1 {
        table.categories = keys
            .iter()
            .map(|k| {
                if k.starts_with("产品：") {
                    "产品"
                } else if k.starts_with("项目：") {
                    "项目"
                } else if k.starts_with("科目：") {
                    "科目"
                } else {
                    "总览"
                }
            })
            .map(str::to_owned)
            .collect();
    }
    if kind == 8 {
        table.categories = keys
            .iter()
            .map(|k| {
                match fs
                    .iter()
                    .zip(ps)
                    .filter_map(|(f, p)| f.bases.get(k).map(|b| (p.to, b.as_str())))
                    .max_by_key(|x| x.0)
                    .map(|x| x.1)
                {
                    Some("负债合计") => "负债",
                    Some("权益合计") => "权益",
                    Some("营业收入") => "损益",
                    _ => "资产",
                }
            })
            .map(str::to_owned)
            .collect();
    }
    if category == "净资产结构"
        || category == "资本结构" && fs.iter().any(|f| f.version.starts_with("民非"))
    {
        for s in &mut table.names {
            if s == "权益合计" {
                *s = "净资产合计".into();
            }
        }
    }
    let mut bases = match kind {
        0 => vec![base.as_str()],
        2 => vec!["", "营业收入"],
        _ => vec![],
    };
    if kind == 2 {
        let selected = if a["expenseBases"].is_array() || a["kind"] != 2 {
            &a["expenseBases"]
        } else {
            &a["bases"]
        };
        for key in arr(selected).iter().map(strv) {
            if !bases.contains(&key) {
                bases.push(key);
            }
        }
    }
    let ids = keys
        .iter()
        .enumerate()
        .map(|(i, k)| {
            fs.iter()
                .map(|f| {
                    if kind == 7 {
                        f.parties.get(&party[i]).map_or(0, |x| x[rank])
                    } else if !f.plain
                        && (k.contains("毛利")
                            || k.contains("存货周转")
                            || matches!(k.as_str(), "流动比率" | "速动比率"))
                    {
                        0
                    } else {
                        f.id(k)
                    }
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    // 统计按每行有依据的可比期判定。相同区间重复输入不能增加样本数。
    let last = ps.last().unwrap();
    let histories = if matches!(kind, 6 | 8) {
        ids.iter()
            .zip(&keys)
            .map(|(row, k)| {
                let mut seen = Set::new();
                row.iter()
                    .enumerate()
                    .filter_map(|(j, &id)| {
                        let p = &ps[j];
                        let point = fs[j].points.contains(k);
                        ((p.ok || point)
                            && g.0[id].value.is_some()
                            && (point && p.to % 100 == last.to % 100
                                || serial(p.to) - serial(p.from)
                                    == serial(last.to) - serial(last.from))
                            && (kind != 6
                                || if point {
                                    p.to % 100 == last.to % 100
                                } else {
                                    p.from % 100 == last.from % 100
                                })
                            && fs[j].meaning.get(k) == fs.last().unwrap().meaning.get(k)
                            && seen.insert((p.from, p.to)))
                        .then_some(id)
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    } else {
        vec![]
    };
    let stats = histories.iter().any(|h| h.len() >= 3);
    let years = (last.to - ps[0].to) / 100;
    let cagr = kind == 6 && stats && years > 0 && last.to % 100 == ps[0].to % 100;
    for (j, p) in ps.iter().enumerate() {
        let label = if matches!(kind, 3 | 5 | 9) {
            p.label.clone()
        } else {
            p.label.replace(" 已年化", "")
        };
        let value = if kind == 7 {
            format!(
                "{label} {}",
                ["余额", "借方发生", "贷方发生", "销售收入"][rank]
            )
        } else {
            label.clone()
        };
        let mut h = vec![("value", value)];
        if kind == 2 {
            table
                .changes
                .push(p.prior.map(|_| table.headers.len() + h.len()));
        }
        let date = label.split_whitespace().next().unwrap_or_default();
        let prefix = if ps.len() > 2 {
            format!("{date} ")
        } else {
            String::new()
        };
        if j > 0 {
            let delta = if matches!(kind, 1 | 3 | 4 | 5 | 9) {
                "变动"
            } else {
                "增减额"
            };
            h.push(("delta", format!("{prefix}{delta}")));
            h.push((
                "rate",
                format!("{prefix}{}", if kind == 6 { "增长率" } else { "变动率" }),
            ));
        }
        if kind == 0 {
            let idx = table.headers.len() + h.len();
            table.ratios.push(idx);
            table.changes.push((j > 0).then_some(idx + 1));
        }
        for b in &bases {
            let label = match *b {
                "" => "默认分母",
                "资产合计" => "资产总额",
                "负债合计" => "负债总额",
                x => x,
            };
            if kind == 2 && *b == "营业收入" {
                table.ratios.push(table.headers.len() + h.len());
            }
            let title = match (kind, *b) {
                (2, "") => "内部结构占比".to_owned(),
                (2, "营业收入") => "费用率 占营业收入".to_owned(),
                _ => format!("占{label}"),
            };
            h.push(("ratio", format!("{date} {title}")));
            if j > 0 {
                let name = if kind == 2 && *b == "营业收入" {
                    "费用率".to_owned()
                } else if bases.len() > 1 {
                    title
                } else {
                    String::new()
                };
                h.push(("pp", format!("{prefix}{name}变动(百分点)")))
            }
        }
        if cagr && j + 1 == ps.len() {
            h.push(("cagr", format!("{years}年复合增长率")))
        }
        if kind == 7 {
            h.extend(["占比", "累计占比"].map(|k| ("ratio", format!("{date} {k}"))));
            h.extend(
                additional
                    .iter()
                    .filter(|(i, _)| *i != rank)
                    .map(|(_, k)| ("value", format!("{date} {k}"))),
            );
        }
        if kind == 8 && stats {
            h.push(("rank", format!("{date} 期间排名")));
            if j + 1 == ps.len() {
                h.extend(["同期均值", "最大值", "最小值"].map(|k| ("stat", k.to_string())))
            }
        }
        for (role, title) in h {
            table.roles.push(role.to_owned());
            table.headers.push(title);
            table.columns.push(j)
        }
    }
    let mut totals = vec![];
    if kind == 7 {
        let zero = g.input("零", "0");
        for j in 0..ps.len() {
            let cells = ids
                .iter()
                .map(|r| r[j])
                .filter(|&id| id != 0)
                .map(|id| {
                    if rank == 0 {
                        g.op("正向余额", "max", &[id, zero])
                    } else {
                        id
                    }
                })
                .collect::<Vec<_>>();
            totals.push(g.op("排名口径合计", "sum", &cells))
        }
    }
    let mut running = vec![0; ps.len()];
    for (i, k) in keys.iter().enumerate() {
        let mut row = vec![];
        if kind == 0
            && (if category == "资本结构" {
                k != "负债和权益合计"
            } else {
                !k.starts_with("其中")
                    && fs
                        .iter()
                        .any(|f| f.meaning.get(k).is_some_and(|m| m[0]["kind"].is_string()))
            })
        {
            table.details.push(i);
        }
        let mut ratios = vec![];
        let history = histories.get(i).map(Vec::as_slice).unwrap_or_default();
        let default = |f: &Frame| {
            groups
                .get(k)
                .or_else(|| f.bases.get(k))
                .cloned()
                .unwrap_or_default()
        };
        if kind == 0 && bases.contains(&"") && k != "营业收入" {
            table.names[i] = format!(
                "{k}（占{}）",
                fs.iter()
                    .map(default)
                    .find(|s| !s.is_empty())
                    .unwrap_or_default()
            )
        }
        for (j, p) in ps.iter().enumerate() {
            let x = ids[i][j];
            let prior = |p: &Period| {
                if fs[j].points.contains(k) || kind == 7 && rank == 0 {
                    p.point_prior
                } else {
                    p.prior
                }
            };
            let comparable = prior(p).filter(|&n| fs[n].meaning.get(k) == fs[j].meaning.get(k));
            let y = comparable.map_or(0, |n| ids[i][n]);
            let z = comparable
                .and_then(|n| prior(&ps[n]))
                .filter(|&n| fs[n].meaning.get(k) == fs[j].meaning.get(k))
                .map_or(0, |n| ids[i][n]);
            if kind == 8 {
                let reason = rules::alerts(a, g.0[x].value, g.0[y].value, g.0[z].value);
                if !reason.is_empty() {
                    table.hits.insert(format!("{i}:{j}"), reason);
                }
            }
            row.push(x);
            if j > 0 {
                row.push(g.op("变动", if g.0[x].percent { "pp" } else { "sub" }, &[x, y]));
                row.push(if g.0[x].percent {
                    0
                } else {
                    g.op("变动率", "rate", &[x, y])
                })
            }
            let mut now = vec![];
            for (b, base) in bases.iter().enumerate() {
                let key = if base.is_empty() {
                    default(&fs[j])
                } else {
                    base.to_string()
                };
                let applicable = kind != 0
                    || categories(&fs[j].version)
                        .iter()
                        .any(|(cat, choices)| *cat == category && choices.contains(&key.as_str()));
                let den = fs[j].id(&key);
                let id = if kind == 2 && k == "营业收入" && b < 2 {
                    g.blank(k, State::不适用, "费用率参考基准")
                } else if !applicable {
                    g.blank(&key, State::不适用, "本制度不适用此分母")
                } else if kind == 0
                    && (den == 0 || g.0[den].state == State::无业务)
                    && g.0[x].state != State::无业务
                {
                    g.blank(&key, State::缺依据, "本期缺少所选主分母，未切换口径")
                } else {
                    g.op(&format!("占{key}"), "ratio", &[x, den])
                };
                row.push(id);
                now.push(id);
                if j > 0 {
                    let old = comparable.map_or(0, |n| ratios.get(n).map_or(0, |r: &Vec<Id>| r[b]));
                    row.push(
                        if comparable.is_some_and(|n| {
                            fs[n].version == fs[j].version
                                && (kind != 0 || fs[n].meaning.get(&key) == fs[j].meaning.get(&key))
                        }) {
                            g.op("占比变化", "pp", &[id, old])
                        } else {
                            g.blank("占比变化", State::不适用, "比较期、制度或分母含义不同")
                        },
                    )
                }
            }
            ratios.push(now);
            if cagr && j + 1 == ps.len() {
                row.push(
                    if history.len() >= 3
                        && history.contains(&x)
                        && history.contains(&ids[i][0])
                        && fs[0].meaning.get(k) == fs[j].meaning.get(k)
                    {
                        let n = g.input("间隔年数", &years.to_string());
                        g.op("复合增长率", "cagr", &[x, ids[i][0], n])
                    } else {
                        0
                    },
                )
            }
            if kind == 7 {
                let included = x != 0 && (rank != 0 || g.0[x].value.is_some_and(|n| n > 0.));
                let pct = if included {
                    g.op("占比", "ratio", &[x, totals[j]])
                } else {
                    0
                };
                if included {
                    running[j] = if running[j] == 0 {
                        pct
                    } else {
                        g.op("占比累计", "sum", &[running[j], pct])
                    }
                }
                let v = fs[j].parties.get(&party[i]).copied().unwrap_or_default();
                row.extend([pct, if included { running[j] } else { 0 }]);
                row.extend(
                    additional
                        .iter()
                        .filter(|(i, _)| *i != rank)
                        .map(|(i, _)| v[*i]),
                );
            }
            if kind == 8 && stats {
                if history.len() < 3 {
                    row.push(0);
                    if j + 1 == ps.len() {
                        row.extend([0; 3]);
                    }
                    continue;
                }
                let mut deps = vec![x];
                deps.extend(history);
                row.push(if history.contains(&x) {
                    g.op("排名", "rank", &deps)
                } else {
                    0
                });
                if j + 1 == ps.len() {
                    for op in ["avg", "max", "min"] {
                        row.push(g.op(op, op, history))
                    }
                }
            }
        }
        for id in &mut row {
            if *id == 0 {
                *id = g.blank(k, State::不适用, "本制度或比较期不适用");
            }
        }
        table.rows.push(row)
    }
    Ok(table)
}
