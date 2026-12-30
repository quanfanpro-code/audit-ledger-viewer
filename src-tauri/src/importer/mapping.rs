use super::read::Sheet;
use anyhow::{ensure, Result};
use regex::Regex;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

#[derive(Default, Clone, Serialize, Deserialize, Debug)]
pub struct Card {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dimension_note: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aux_groups: Vec<AuxGroup>,
    #[serde(default)]
    pub hidden: usize,
    #[serde(default)]
    pub year: String,
    #[serde(default)]
    pub matched: String,
    #[serde(default)]
    pub start_period: String,
    #[serde(default)]
    pub skipped: Vec<usize>,
    #[serde(default)]
    pub date_conflicts: Vec<usize>,
    #[serde(default)]
    pub status_conflicts: Vec<usize>,
    #[serde(default)]
    pub error: String,
    pub file: String,
    pub sheet: String,
    pub format: String,
    pub header: usize,
    pub depth: usize,
    pub kind: String,
    pub labels: Vec<String>,
    pub fields: Vec<String>,
    pub sample: Vec<String>,
    pub sig: String,
    pub period: String,
    pub cover: String,
    #[serde(default)]
    pub year_start: bool,
    pub cumulative: bool,
    pub known: bool,
    pub warning: String,
    pub org: String,
    pub book: String,
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct AuxGroup {
    pub rawp: String,
    pub firstp: i64,
    pub code: String,
    pub dims: String,
    pub cover: i64,
    pub included: String,
    pub lines: Vec<i64>,
}

// 仅去掉最外层，保留“项目编号·编码”中的“编号”。
fn suffix(label: &str) -> Option<(&str, usize)> {
    let raw = label.split('#').next()?;
    ["编码", "名称", "代码", "编号"].iter().find_map(|s| {
        let key = raw.strip_suffix(s)?.trim_end_matches(['·', '_', '-']);
        (!key.is_empty()).then_some((key, usize::from(*s == "名称")))
    })
}
fn base(label: &str) -> &str {
    suffix(label).map_or_else(|| label.split('#').next().unwrap_or(label), |v| v.0)
}
pub fn dimension<'a>(label: &'a str, key: &'a str) -> &'a str {
    let base = base(label);
    if matches!(key, "项目" | "产品") && base.contains(key) && base != key {
        base
    } else {
        key
    }
}

// 迁移只按当时的“·编码/·名称”规则重放，不能引入新维度。
pub fn legacy_headers(card: &mut Card) {
    fill_pairs(card, true);
}
pub fn paired_headers(card: &mut Card) {
    fill_pairs(card, false);
}
fn fill_pairs(card: &mut Card, legacy: bool) {
    let mut groups = BTreeMap::<&str, [Vec<usize>; 2]>::new();
    for (i, label) in card.labels.iter().enumerate() {
        if legacy {
            let raw = label.split('#').next().unwrap_or(label);
            for (side, end) in ["·编码", "·名称"].iter().enumerate() {
                if let Some(key) = raw
                    .strip_suffix(end)
                    .filter(|s| !s.is_empty() && !s.contains("辅助"))
                {
                    groups.entry(key).or_default()[side].push(i);
                }
            }
        } else if let Some((key, side)) = suffix(label) {
            if !matches!(
                key,
                "科目"
                    | "会计科目"
                    | "总账科目"
                    | "一级科目"
                    | "一级"
                    | "科目级次"
                    | "公司"
                    | "企业"
                    | "主体"
                    | "核算组织"
                    | "核算单位"
                    | "单位"
                    | "账簿"
                    | "账套"
                    | "凭证"
                    | "凭证类型"
                    | "凭证类别"
                    | "分录"
                    | "单据"
                    | "年度"
                    | "期间"
                    | "会计期间"
                    | "月份"
                    | "币种"
                    | "货币"
                    | "计量单位"
                    | "汇率"
                    | "数量"
                    | "单价"
                    | "辅助"
                    | "辅助核算"
                    | "辅助类别"
                    | "辅助类型"
                    | "核算项目"
                    | "核算维度"
            ) {
                groups.entry(key).or_default()[side].push(i);
            }
        }
    }
    let mut added = Vec::new();
    for (kind, [codes, names]) in groups {
        if codes.len() != names.len() {
            if !legacy && !codes.is_empty() && !names.is_empty() {
                card.warning
                    .push_str(&format!("{kind}编码和名称列数不一致，请核对。"));
            }
            continue;
        }
        for (i, j) in codes.into_iter().zip(names) {
            if [i, j]
                .iter()
                .all(|&k| card.fields.get(k).is_some_and(String::is_empty))
            {
                card.fields[i] = format!("维度:{kind}");
                card.fields[j] = card.fields[i].clone();
                added.push(kind);
            }
        }
    }
    if !legacy && !added.is_empty() {
        added.dedup();
        let action = if card.known {
            "旧模板已补齐"
        } else {
            "自动识别"
        };
        card.dimension_note = format!("{action}辅助维度：{}", added.join("、"));
    }
}
pub fn field(s: &str) -> String {
    if matches!(s, "科目级次" | "一级编码" | "一级科目") {
        return s.to_owned();
    }
    let has = |parts: &[&str]| parts.iter().any(|p| s.contains(p));
    let f = if has(&[
        "科目编码",
        "科目代码",
        "科目编号",
        "科目号",
        "科目代号",
        "科目码",
        "AccountNumber",
        "HKONT",
        "RACCT",
    ]) || matches!(
        s,
        "编码" | "总账科目" | "总帐科目" | "G/LAccount" | "GLAccount"
    ) {
        "科目编码"
    } else if has(&[
        "科目名称",
        "科目全称",
        "科目名",
        "G/LAccountName",
        "AccountName",
        "总账科目长文本",
        "短文本",
    ]) || s == "名称"
    {
        "科目名称"
    } else if has(&[
        "核算组织",
        "公司",
        "主体",
        "核算单位",
        "企业名称",
        "CompanyCode",
        "BUKRS",
    ]) {
        "公司"
    } else if has(&["账簿", "账套", "Ledger", "RLDNR"]) {
        "账簿"
    } else if has(&["状态", "作废", "过账标志"]) {
        "状态"
    } else if has(&["日期", "凭证时间", "PostingDate", "记账时间", "BUDAT"]) {
        "日期"
    } else if has(&["年度", "年份", "FiscalYear", "GJAHR"]) {
        "年度"
    } else if has(&["期间", "月份", "会计期", "PostingPeriod", "MONAT"]) || s == "月" {
        "期间"
    } else if has(&["凭证类别", "凭证类型", "凭证种类", "凭证字"]) && !s.contains("号")
    {
        "凭证字"
    } else if has(&[
        "凭证号",
        "凭证编号",
        "凭证代码",
        "DocumentNumber",
        "会计凭证号",
        "BELNR",
        "凭证字号",
        "凭证号码",
        "字号",
        "凭证No",
    ]) || s == "凭证"
    {
        "凭证号"
    } else if has(&[
        "摘要",
        "业务说明",
        "业务内容",
        "行项目文本",
        "ItemText",
        "SGTXT",
    ]) {
        "摘要"
    } else if has(&["单价"]) {
        "单价"
    } else if has(&["数量"]) {
        "数量"
    } else if has(&["计量单位"]) || s == "单位" {
        "单位"
    } else if has(&["汇率"]) {
        "汇率"
    } else if has(&["币种", "货币名称"]) {
        "币种"
    } else if has(&["原币", "外币"]) && !has(&["本位币", "本币"]) {
        if s.contains('贷') {
            "原币贷"
        } else {
            "原币借"
        }
    } else if has(&["启用辅助", "辅助核算标志"]) {
        "启用辅助"
    } else if has(&["辅助类别", "辅助类型", "核算类别", "核算项目类别"]) {
        "类别"
    } else if has(&["产品", "项目"]) && !has(&["辅助项目", "核算项目", "行项目"]) {
        return format!(
            "维度:{}",
            dimension(
                s,
                if s.contains("产品") {
                    "产品"
                } else {
                    "项目"
                }
            )
        );
    } else if has(&["辅助", "核算维度", "核算项目"]) {
        "辅助"
    } else if has(&[
        "客户",
        "供应商",
        "项目",
        "部门",
        "员工",
        "职员",
        "个人",
        "往来单位",
        "产品",
        "物料",
        "银行账户",
        "账号",
        "开户行",
        "贷款行",
        "仓库",
        "车辆",
        "自定义",
        "合同",
        "增值税",
        "税额",
        "客商",
    ]) {
        return format!("维度:{}", base(s));
    } else if has(&["分录号", "分录行", "行号"]) {
        "分录号"
    } else {
        let side = if has(&[
            "方向",
            "借/贷标识",
            "Debit/Credit",
            "SHKZG",
            "借贷",
            "借/贷",
        ]) {
            "方向"
        } else if s.contains("Debit") || s.contains('借') || s.contains("收入") {
            "借"
        } else if s.contains("Credit") || s.contains('贷') || s.contains("付出") {
            "贷"
        } else {
            "金额"
        };
        for (words, prefix) in [
            (&["期初", "月初"][..], "期初"),
            (&["年初"][..], "年初"),
            (&["期末", "月末", "年末"][..], "期末"),
            (&["累计", "累积"][..], "累计"),
        ] {
            if has(words) {
                return format!("{prefix}{side}");
            }
        }
        if side != "金额"
            || has(&[
                "金额",
                "发生额",
                "本币",
                "本位币",
                "AmountinLocalCurrency",
                "DMBTR",
            ])
        {
            side
        } else {
            ""
        }
    };
    f.to_owned()
}
pub fn skip(s: &Sheet, card: &Card, i: usize) -> bool {
    let row = &s.rows[i];
    if row.iter().all(|v| v.trim().is_empty()) {
        return true;
    }
    let field = |name: &str| {
        card.fields
            .iter()
            .position(|x| x == name)
            .and_then(|j| row.get(j))
            .map_or("", |x| x.trim())
    };
    let code = field("科目编码");
    let start = card.header - 1;
    if s.rows[start..start + card.depth].iter().any(|h| {
        let same = |a: &String, b: &String| a.trim() == b.trim();
        h.iter().filter(|x| !x.trim().is_empty()).count() >= 2
            && h.iter().zip(row).all(|(a, b)| same(a, b))
            && h.iter()
                .skip(row.len())
                .chain(row.iter().skip(h.len()))
                .all(|x| x.trim().is_empty())
    }) {
        return true;
    }
    let label = |v: &str| {
        matches!(
            v.trim()
                .trim_end_matches(['：', ':'])
                .replace([' ', '　'], "")
                .as_str(),
            "承前页"
                | "过次页"
                | "转次页"
                | "本页小计"
                | "本页合计"
                | "本月合计"
                | "本年累计"
                | "本期合计"
                | "累计"
                | "小计"
                | "合计"
                | "总计"
                | "期初余额"
                | "期末余额"
        )
    };
    if !code.is_empty() && !label(code) || !field("凭证号").is_empty() && !label(field("凭证号"))
    {
        return false;
    }
    label(code)
        || label(field("科目名称"))
        || label(field("摘要"))
        || label(field("凭证号"))
        || row.first().is_some_and(|v| label(v))
}
#[derive(Serialize, Deserialize)]
pub struct Template(
    pub String,
    pub BTreeMap<String, String>,
    #[serde(default)] pub u8,
);

pub fn template(card: &Card) -> Result<String> {
    Ok(serde_json::to_string(&Template(
        card.kind.clone(),
        card.labels
            .iter()
            .cloned()
            .zip(card.fields.clone())
            .collect::<BTreeMap<_, _>>(),
        2,
    ))?)
}
pub fn identify(c: &Connection, s: &Sheet, start: usize, depth: usize, auto: bool) -> Result<Card> {
    let mut card = Card {
        hidden: s.hidden,
        file: s.file.clone(),
        sheet: s.sheet.clone(),
        format: s.format.clone(),
        ..Default::default()
    };
    let clean = |s: &str| s.replace([' ', '\n', '\r', '　', '\t'], "");
    let head = if s.handoff.is_some() {
        0
    } else if start > 0 {
        start - 1
    } else {
        s.rows
            .iter()
            .take(100)
            .enumerate()
            .find_map(|(i, row)| {
                let direct = row.iter().any(|l| field(&clean(l)) == "科目编码");
                let group = row
                    .iter()
                    .any(|l| matches!(clean(l).as_str(), "科目" | "会计科目" | "总账科目"));
                let child = s.rows.get(i + 1).is_some_and(|next| {
                    next.iter().any(|x| {
                        matches!(
                            clean(x).as_str(),
                            "编码" | "代码" | "编号" | "科目编码" | "科目代码"
                        )
                    })
                });
                (direct && row.iter().filter(|s| !s.trim().is_empty()).count() > 1
                    || group && child)
                    .then_some(i)
            })
            .unwrap_or(0)
    };
    ensure!(head < s.rows.len(), "表头超出范围");
    let mut n = 1;
    if s.handoff.is_some() {
        n = 1;
    } else if depth == 0 {
        while n < 4
            && s.rows.get(head + n).is_some_and(|r| {
                // 期初、期末方向列都写“贷方”或“借方”时，首行数据不能吞作表头。
                if s.rows[head].iter().zip(r).any(|(label, v)| {
                    matches!(v.trim(), "借" | "贷" | "借方" | "贷方")
                        && field(&clean(label)).ends_with("方向")
                }) {
                    return false;
                }
                r.iter()
                    .filter(|v| {
                        matches!(
                            clean(v).as_str(),
                            "借方"
                                | "贷方"
                                | "借"
                                | "贷"
                                | "金额"
                                | "方向"
                                | "本币"
                                | "本位币"
                                | "原币"
                                | "借方金额"
                                | "贷方金额"
                                | "本币金额"
                                | "本位币金额"
                                | "原币金额"
                                | "编码"
                                | "代码"
                                | "名称"
                                | "编号"
                                | "凭证编号"
                                | "记账日期"
                                | "科目代码"
                                | "科目编码"
                                | "科目名称"
                                | "余额"
                                | "数量"
                                | "单价"
                        )
                    })
                    .count()
                    >= 2
            })
        {
            n += 1
        }
    } else {
        n = depth
    }
    ensure!(n <= 8 && head + n <= s.rows.len(), "请核对表头行数");
    card.header = head + 1;
    card.depth = n;
    let header = &s.rows[head..head + n];
    let width = header.iter().map(Vec::len).max().unwrap_or(0);
    let mut labels = vec![String::new(); width];
    for (i, row) in header.iter().enumerate() {
        let mut last = String::new();
        for (j, label) in labels.iter_mut().enumerate() {
            let mut v = row
                .get(j)
                .cloned()
                .unwrap_or_default()
                .replace([' ', '\n', '\r', '　'], "");
            if !v.is_empty() {
                last = v.clone()
            } else if let Some(&(_, left, _, _)) = s
                .merges
                .iter()
                .find(|&&(y, x, _, end)| y == head + i && x < j && j <= end)
            {
                v = row.get(left).map(|s| clean(s)).unwrap_or_default();
            } else if i + 1 < n && header[i + 1].get(j).is_some_and(|x| !x.is_empty()) {
                v = last.clone()
            }
            label.push_str(&v)
        }
    }
    let mut seen = HashSet::new();
    for (i, v) in labels.iter_mut().enumerate() {
        card.fields.push(String::new());
        if v.is_empty() || !seen.insert(v.clone()) {
            *v = format!("{v}#{}", i + 1)
        }
    }
    card.labels = labels;
    paired_headers(&mut card);
    for (label, f) in card.labels.iter().zip(&mut card.fields) {
        if f.is_empty() {
            *f = field(label.split('#').next().unwrap_or(label));
        }
    }
    card.sample = s
        .rows
        .iter()
        .skip(head + n)
        .find(|r| r.iter().any(|v| !v.is_empty()))
        .cloned()
        .unwrap_or_default();
    let pre = s.rows[..head]
        .iter()
        .flatten()
        .cloned()
        .collect::<Vec<_>>()
        .join(" ");
    let title = format!("{}｜{}｜{pre}", s.file, s.sheet);
    super::matching::identify(s, &title, &mut card);
    for cap in Regex::new(
        r"(核算组织|核算单位|单位名称|公司名称|公司|账簿名称|账簿|账套)[：: ]+\s*([^ ,，;\n]+)",
    )?
    .captures_iter(&pre)
    {
        let dst = if cap[1].starts_with('账') {
            &mut card.book
        } else {
            &mut card.org
        };
        ensure!(dst.is_empty() || dst == &cap[2], "{}", super::MIX);
        *dst = cap[2].to_string()
    }
    let has = |x: &str| card.fields.iter().any(|v| v == x);
    let dated = card
        .fields
        .iter()
        .position(|v| v == "日期")
        .is_some_and(|j| {
            s.rows
                .iter()
                .skip(head + n)
                .any(|row| row.get(j).is_some_and(|v| !v.trim().is_empty()))
        });
    let detail = has("凭证号")
        || (dated || title.contains("序时账") || title.contains("明细账"))
            && !card
                .fields
                .iter()
                .any(|f| f.starts_with("期初") || f.starts_with("期末"));
    let aux = [
        "辅助明细",
        "辅助核算明细",
        "辅助余额",
        "辅助核算余额",
        "辅助账",
        "项目余额",
    ]
    .iter()
    .any(|s| title.contains(s));
    card.kind = match (has("科目编码"), detail, aux) {
        (false, _, _) => "",
        (true, true, false) => "J",
        (true, true, true) => "A",
        (true, false, true) => "H",
        _ => "B",
    }
    .into();
    card.cumulative = !detail
        && (has("累计借") && !has("借")
            || pre.contains("累计")
            || pre.contains("1至")
            || card.year_start);
    card.cover = if title.contains("不含调整") || title.contains("不含13期") {
        "12".into()
    } else if let Some(m) = Regex::new(
        r"(?:^|[^不未])含\s*(?:第)?([A-Za-z0-9]+(?:[、,，][A-Za-z0-9]+)*)期(?:$|[^\w、,，])",
    )?
    .captures(&title)
    {
        m[1].to_owned()
    } else {
        String::new()
    };
    let mut sorted = card.labels.clone();
    sorted.sort();
    card.sig = serde_json::to_string(&(if aux { "辅" } else { "主" }, sorted))?;
    if let Some(cap) = Regex::new(r"^\d{4}年_(.+)_(?:科目余额表|序时账)\.xlsx$")?.captures(&s.file)
    {
        if !cap[1].bytes().all(|b| b.is_ascii_digit()) {
            super::parse::single(&mut card.org, &cap[1])?;
        }
    }
    if let Some(h) = &s.handoff {
        ensure!(head == 0 && n == 1, "账表说明的表头位置不符");
        card.fields = h.fields.clone();
        card.kind = if s.sheet == "序时账" { "J" } else { "B" }.into();
        if !h.meta["公司名称"].is_empty() {
            card.org = h.meta["公司名称"].clone();
        }
        card.book = h.meta["账簿名称"].clone();
        card.year = h.meta["年度"].clone();
        if card.year.contains('-') {
            card.year.clear();
        }
        card.period.clear();
        card.matched.clear();
        card.cover.clear();
        card.cumulative = card.fields.iter().any(|s| s == "累计借");
        card.year_start = card.cumulative;
        if card.kind == "B" {
            card.period = h.meta["截止期间"].clone();
            card.start_period = h.meta["起始期间"].clone();
            if card.period.is_empty() {
                super::matching::identify(s, &title, &mut card);
                if card.period.is_empty() {
                    card.period = h.meta["年度"].clone();
                }
            } else {
                card.matched = format!("账表说明 {} 至 {}", card.start_period, card.period);
            }
            if card.cumulative && card.period.get(4..).is_some_and(|m| m > "12") {
                card.period.replace_range(4.., "12");
            }
            card.cover = match h.meta["含调整期"].as_str() {
                "是" => h.meta["调整期范围"].clone(),
                "否" => "12".into(),
                _ => String::new(),
            };
        }
        card.dimension_note.clear();
        card.warning.clear();
        if matches!(h.meta["金额精度"].as_str(), "5" | "6") {
            card.warning = "原表精度超过四位，入账按四位小数舍入，原值保留在来源行。".into();
        }
        card.known = true;
        return Ok(card);
    }
    if !auto {
        let old: Option<String> = c
            .query_row(
                "SELECT mapping FROM templates WHERE sig=?",
                [&card.sig],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(old) = old {
            let Template(kind, map, version) = serde_json::from_str(&old)?;
            card.kind = kind;
            card.fields = card
                .labels
                .iter()
                .map(|s| map.get(s).cloned().unwrap_or_default())
                .collect();
            card.known = true;
            card.dimension_note.clear();
            if version < 2 {
                for (label, f) in card.labels.iter().zip(&mut card.fields) {
                    if f.is_empty()
                        && matches!(label.as_str(), "科目级次" | "一级编码" | "一级科目")
                    {
                        *f = label.clone();
                        card.dimension_note
                            .push_str(&format!("旧模板已补齐{label}。"));
                    }
                }
            }
            if version == 0 {
                paired_headers(&mut card);
            }
        }
    }
    if !card.known {
        paired_headers(&mut card);
        for key in [
            "借",
            "贷",
            "金额",
            "科目编码",
            "凭证号",
            "期间",
            "期初金额",
            "期末金额",
        ] {
            let ids: Vec<_> = card
                .fields
                .iter()
                .enumerate()
                .filter(|(_, v)| *v == key)
                .map(|(i, _)| i)
                .collect();
            if ids.len() > 1 {
                let preferred: Vec<_> = ids
                    .iter()
                    .filter(|&&i| {
                        card.labels[i].contains("本位币") || card.labels[i].contains("本币")
                    })
                    .collect();
                if preferred.len() == 1 {
                    for &i in &ids {
                        if i != *preferred[0] {
                            card.fields[i].clear()
                        }
                    }
                } else {
                    card.warning.push_str(&format!("多个{key}列，须指定。"))
                }
            }
        }
    }
    if !s.notice.is_empty() {
        card.warning.push_str(&s.notice);
    }
    if s.optional && !auto && start == 0 {
        card.kind.clear();
        card.known = false;
    }
    Ok(card)
}
