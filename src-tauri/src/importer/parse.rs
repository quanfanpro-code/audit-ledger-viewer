use super::{mapping::Card, read::Sheet, MIX};
use anyhow::{bail, ensure, Context, Result};
use chrono::NaiveDate;
use rusqlite::{params, Connection};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    sync::LazyLock,
};

pub fn amount(v: &str) -> Result<Option<i64>> {
    let v = v.trim();
    if matches!(v, "" | "-" | "—") {
        return Ok(None);
    }
    let raw = v.replace([',', '，', '￥', ' '], "").replace('−', "-");
    let (negative, num) = if let Some(n) = raw
        .strip_prefix('(')
        .and_then(|n| n.strip_suffix(')'))
        .or_else(|| raw.strip_prefix('（').and_then(|n| n.strip_suffix('）')))
        .or_else(|| raw.strip_prefix('-'))
        .or_else(|| raw.strip_suffix('-'))
    {
        (true, n)
    } else {
        (false, raw.strip_prefix('+').unwrap_or(&raw))
    };
    let (whole, frac) = num.split_once('.').unwrap_or((num, ""));
    ensure!(
        (!whole.is_empty() || !frac.is_empty())
            && whole
                .bytes()
                .chain(frac.bytes())
                .all(|c| c.is_ascii_digit()),
        "无法识别金额 {v}"
    );
    let mut n = if whole.is_empty() {
        0
    } else {
        whole.parse::<i128>().ok().context("金额超限")?
    }
    .checked_mul(10000)
    .context("金额超限")?;
    let f = format!("{frac}00000");
    n = n
        .checked_add(f[..4].parse::<i128>().ok().context("金额格式有误")?)
        .context("金额超限")?;
    if f.as_bytes()[4] > b'5'
        || f.as_bytes()[4] == b'5' && (n % 2 != 0 || f[5..].bytes().any(|b| b != b'0'))
    {
        n = n.checked_add(1).context("金额超限")?
    }
    let n = i64::try_from(n).context("金额超限")?;
    Ok(Some(if negative { -n } else { n }))
}
fn date(s: &str) -> Result<String> {
    if s.is_empty() {
        return Ok(String::new());
    }
    let t = s
        .trim_end_matches('日')
        .replace(['年', '月', '/', '.'], "-");
    let v = t.split([' ', 'T']).next().unwrap_or("");
    let d = NaiveDate::parse_from_str(
        v,
        if v.contains('-') {
            "%Y-%m-%d"
        } else {
            "%Y%m%d"
        },
    )
    .or_else(|_| {
        v.parse::<i64>()
            .ok()
            .filter(|i| (10000..90000).contains(i))
            .and_then(|i| {
                NaiveDate::from_ymd_opt(1899, 12, 30)?.checked_add_days(chrono::Days::new(i as u64))
            })
            .context("日期无法识别")
    })?;
    let day = d.to_string();
    ensure!(
        day.as_bytes().get(4) == Some(&b'-') && day.is_ascii(),
        "日期无法识别"
    );
    Ok(day)
}
// 整数期间沿用原凭证键。扩展期间用带年度的文本键，不能把汇总用的 p 当成原始期间。
const MISSING: &str = "期间格式有误，请核对年度、年月或调整期标识";
fn period(raw: &str, year: &str, day: &str, manual: &str) -> Result<(i64, String)> {
    if raw.is_empty() && day.is_empty() && !manual.trim().is_empty() {
        let input = manual.trim();
        ensure!(
            input.len() >= 4
                && (!input.bytes().all(|b| b.is_ascii_digit()) || matches!(input.len(), 4 | 6)),
            "{MISSING}"
        );
    }
    let raw = if raw.is_empty() {
        // 常规账表可能跨月，文件名里的普通月份不能覆盖每行实际日期。
        if day.is_empty()
            || matches!(manual, "年末调整" | "调整期")
            || manual
                .get(4..)
                .is_some_and(|s| s.starts_with('-') || s.parse::<i64>().is_ok_and(|n| n > 12))
        {
            manual.trim()
        } else {
            &day[..7]
        }
    } else {
        raw
    };
    let raw = if raw.is_empty() { year } else { raw };
    if let Ok(y @ 1900..=2199) = raw.trim_end_matches('年').parse::<i64>() {
        return Ok((y * 100 + 12, y.to_string()));
    }
    let fallback = if !year.is_empty() {
        year.trim_end_matches('年')
    } else if !day.is_empty() {
        &day[..4]
    } else {
        manual.get(..4).unwrap_or("")
    };
    let (yr, tail) = match raw.get(..4) {
        Some(y) if raw.len() > 4 && matches!(y.parse::<i64>(), Ok(1900..=2199)) => {
            let tail = &raw[4..];
            let tail = if tail.starts_with("年末") {
                tail
            } else {
                tail.strip_prefix(['年', '-', '/', '.', ' '])
                    .unwrap_or(tail)
            };
            (y, tail)
        }
        _ => (fallback, raw),
    };
    ensure!(!raw.is_empty(), "{MISSING}");
    let y = yr.parse::<i64>().ok().context(MISSING)?;
    ensure!(
        (1900..=2199).contains(&y) && (year.is_empty() || year.trim_end_matches('年') == yr),
        "请核实年度、期间"
    );
    let tail = tail.trim();
    if tail.contains(['月', '/', '-', '.']) && tail.starts_with(|c: char| c.is_ascii_digit()) {
        if let Ok(date) = NaiveDate::parse_from_str(
            &raw.trim_end_matches('日')
                .replace(['年', '月', '/', '.'], "-"),
            "%Y-%m-%d",
        ) {
            let p = date.format("%Y%m").to_string();
            return Ok((p.parse().ok().context("日期无法识别")?, p));
        }
    }
    let number = tail
        .trim_start_matches('第')
        .trim_end_matches(['月', '期'])
        .trim();
    ensure!(
        !tail.is_empty()
            && tail.chars().any(char::is_alphanumeric)
            && !tail.chars().any(char::is_control),
        "请核实期间标识"
    );
    if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) {
        let digits = number.trim_start_matches('0');
        ensure!(!digits.is_empty(), "请核实年度、期间");
        if digits.len() <= 2 {
            let p = y * 100 + digits.parse::<i64>().ok().context("请核实期间")?;
            return Ok((p, p.to_string()));
        }
        return Ok((y * 100 + 99, format!("{y}-{digits}")));
    }
    let tag = tail
        .strip_suffix('期')
        .filter(|v| v.is_ascii() && !v.is_empty())
        .unwrap_or(tail);
    Ok((y * 100 + 99, format!("{y}-{tag}")))
}

fn coverage(p: i64, text: &str) -> Result<(i64, String)> {
    let text = text.trim();
    if matches!(text, "" | "0") {
        return Ok((0, "[]".into()));
    }
    let mut keys = std::collections::BTreeSet::new();
    for token in text
        .split([',', '，', '、', ';', '；', ' '])
        .filter(|v| !v.is_empty())
    {
        let (n, key) = period(token, &(p / 100).to_string(), "", "")?;
        ensure!(n >= p && n / 100 == p / 100, "调整期覆盖不正确");
        if n != p {
            keys.insert(key);
        }
    }
    ensure!(
        text == "12" || !keys.is_empty(),
        "请填写 12 或已含的调整期标识"
    );
    Ok((p, serde_json::to_string(&keys)?))
}
pub fn single(dst: &mut String, v: &str) -> Result<()> {
    if v.is_empty() {
        return Ok(());
    }
    ensure!(dst.is_empty() || dst == v, "{MIX}");
    if dst.is_empty() {
        *dst = v.to_owned()
    }
    Ok(())
}
static RULES: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("科目规则.json")).unwrap());
pub fn primary(code: &str, name: &str, dims: &str, rule: &str, types: usize) -> (String, String) {
    let pairs: Vec<_> = super::dims::parts(dims)
        .filter_map(|x| x.split_once(':'))
        .collect();
    let (main, party) = choose(code, name, &pairs, rule, types);
    (
        super::dims::decode(&main).into_owned(),
        super::dims::decode(&party).into_owned(),
    )
}

// 预览用维度名代替对象值，避免客户和项目同名时反推错列。
pub(super) fn automatic(code: &str, name: &str, dims: &str, types: usize) -> String {
    let keys: Vec<_> = super::dims::parts(dims)
        .filter_map(|x| x.split_once(':').map(|(k, _)| (k, k)))
        .collect();
    choose(code, name, &keys, "", types).0
}

pub(crate) fn party_kind(s: &str) -> bool {
    [
        "客户",
        "供应商",
        "个人",
        "员工",
        "职员",
        "人员档案",
        "职工档案",
        "往来单位",
        "客商",
        "往来对象",
        "往来个人",
    ]
    .iter()
    .any(|k| s.contains(k))
}

fn choose(
    code: &str,
    name: &str,
    pairs: &[(&str, &str)],
    rule: &str,
    types: usize,
) -> (String, String) {
    if pairs.is_empty() {
        return Default::default();
    }
    let matches = |root: &str| code == root || crate::db::balance::is_child_code(root, code);
    let spec = &RULES[code];
    let party = party_kind;
    let nature = if !rule.is_empty() {
        rule
    } else if let Some(k) = spec[1].as_str() {
        k
    } else if ["应收", "应付", "预收", "预付", "往来"]
        .iter()
        .any(|k| name.contains(k))
        || ["1122", "1123", "1221", "2202", "2203", "2241"]
            .iter()
            .any(|s| matches(s))
    {
        "往来单位或个人"
    } else if name.contains("银行存款") || matches("1002") {
        "银行账户"
    } else if name.contains("长期借款") || matches("2501") {
        "贷款行"
    } else {
        ""
    };
    let mut hits = vec![];
    let mut parties = vec![];
    for (k, v) in pairs {
        if party(k) {
            parties.push(*v)
        }
        if nature == *k
            || party(nature) && party(k)
            || nature.contains("银行账户") && matches!(*k, "开户行" | "账号" | "银行账户")
            || nature.contains("项目") && k.contains("项目")
            || spec[2] == 8 && party(k) && rule.is_empty()
        {
            hits.push(*v)
        }
    }
    let exact = pairs.iter().find(|(k, _)| !rule.is_empty() && *k == rule);
    let chosen = if let Some((_, value)) = exact {
        (*value).into()
    } else if types <= 1 && pairs.len() == 1 {
        pairs[0].1.into()
    } else if hits.len() == 1 || !hits.is_empty() && nature.contains("银行账户") {
        hits.join(" ")
    } else {
        "待核".into()
    };
    let obj = if parties.len() == 1 {
        parties[0].into()
    } else {
        String::new()
    };
    (chosen, obj)
}
// 同名专栏按来源列配对，通用列只能补全一个没有矛盾的专栏。
// 每个维度按原列顺序配对，空格只影响这一行的值。两侧列数不一致时分列保留待核。
fn aux_columns(card: &Card) -> Vec<(String, usize, usize)> {
    let mut groups = BTreeMap::<&str, [Vec<usize>; 2]>::new();
    let mut columns = Vec::new();
    for (j, field) in card.fields.iter().enumerate() {
        let label = &card.labels[j];
        let base = label.split('#').next().unwrap_or(label);
        let code = ["编码", "代码", "编号"].iter().any(|s| base.ends_with(s));
        let key = if let Some(key) = field.strip_prefix("维度:") {
            super::mapping::dimension(label, key)
        } else if field == "辅助" {
            if !code && !base.ends_with("名称") {
                columns.push((String::new(), 2, j));
                continue;
            }
            ""
        } else {
            continue;
        };
        groups.entry(key).or_default()[usize::from(!code)].push(j);
    }
    for (key, sides) in groups {
        let uncertain =
            !sides[0].is_empty() && !sides[1].is_empty() && sides[0].len() != sides[1].len();
        for (ix, cols) in sides.iter().enumerate() {
            for (n, &j) in cols.iter().enumerate() {
                let name = if uncertain || key.is_empty() && n > 0 {
                    format!("原文{key}#{}", j + 1)
                } else if n == 0 {
                    key.to_owned()
                } else {
                    format!("{key}#{}", n + 1)
                };
                columns.push((name, ix, j));
            }
        }
    }
    columns
}

fn parse_aux<'a>(
    columns: &[(String, usize, usize)],
    cell: impl Fn(usize) -> &'a str,
    category: &str,
) -> (BTreeMap<String, String>, String, Option<String>) {
    let mut pairs = BTreeMap::<String, [&str; 2]>::new();
    let mut generic = vec![];
    let mut common = [""; 2];
    for (key, ix, j) in columns {
        let v = cell(*j);
        if v.is_empty() {
            continue;
        }
        if *ix == 2 {
            generic.push(v)
        } else if key.is_empty() {
            common[*ix] = v
        } else {
            pairs.entry(key.clone()).or_default()[*ix] = v
        }
    }
    let hint = if common != ["", ""] {
        let mut hits = pairs.iter().filter(|(_, p)| **p == common);
        match (hits.next(), hits.next()) {
            (Some((k, _)), None) => Some(k.clone()),
            _ => None,
        }
    } else {
        None
    };
    let join = |p: [&str; 2]| format!("{} {}", p[0], p[1]).trim().to_owned();
    let mut values = BTreeMap::new();
    if common != ["", ""] {
        let mut hits = pairs.iter_mut().filter(|(k, p)| {
            (category.is_empty() || k.split('#').next() == Some(category))
                && (0..2).all(|i| common[i].is_empty() || p[i].is_empty() || p[i] == common[i])
                && (0..2).any(|i| !common[i].is_empty() && p[i] == common[i])
        });
        if let (Some((_, pair)), None) = (hits.next(), hits.next()) {
            for i in 0..2 {
                if pair[i].is_empty() {
                    pair[i] = common[i]
                }
            }
        } else {
            let name = if category.is_empty() {
                "未拆分".into()
            } else if pairs.contains_key(category) {
                format!("原文{category}")
            } else {
                category.into()
            };
            values.insert(name, join(common));
        }
    }
    let raw = if pairs.is_empty() {
        String::new()
    } else {
        serde_json::to_string(&pairs).unwrap()
    };
    for (k, p) in pairs {
        values.insert(k, join(p));
    }
    for v in generic {
        for part in v
            .split([';', '；', '|', '\n', '，', ','])
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            let (k, val) = part.split_once([':', '：', '=']).unwrap_or((
                if category.is_empty() {
                    "未拆分"
                } else {
                    category
                },
                part,
            ));
            let mut k = k.trim().trim_matches(['[', ']', '【', '】']).to_string();
            let val = val.trim();
            if k == "未拆分" && values.values().filter(|x| x.as_str() == val).count() == 1 {
                continue;
            }
            while let Some(old) = values.get(&k) {
                if old == val {
                    break;
                }
                k = format!("原文{k}");
            }
            values.insert(k, val.into());
        }
    }
    (values, raw, hint)
}

// 空白状态沿用未提供状态的原账。明示且互相矛盾、无法识别的值不进入已记账统计。
fn status_reason<'a>(values: impl Iterator<Item = (&'a str, &'a str)>) -> Option<&'static str> {
    let (mut reason, mut posted, mut unknown) = (None, false, false);
    for (label, raw) in values {
        for part in raw.split(['，', ',', '、', '；', ';', '/']) {
            let mut state = part.trim();
            if state.ends_with(['）', ')']) {
                if let Some((text, _)) = state.split_once(['（', '(']) {
                    state = text.trim();
                }
            }
            match state {
                "" | "未作废" | "非作废" | "非草稿" | "未暂存" | "未作废凭证" => {
                    continue
                }
                "正常" | "有效" | "已过账" | "已记账" | "已入账" | "已审核" => {
                    posted = true
                }
                "作废" | "已作废" | "作废凭证" | "已作废凭证" => {
                    reason = Some("作废")
                }
                "未过账" | "尚未过账" => reason = Some("未过账"),
                "撤销过账" | "已撤销过账" | "已反过账" => reason = Some("已撤销过账"),
                "暂存" | "已暂存" => reason = Some("暂存"),
                "未记账" | "未入账" => reason = Some("未记账"),
                "草稿" | "草稿凭证" => reason = Some("草稿"),
                "是" | "1" | "Y" if label.contains("作废") => reason = Some("作废"),
                "否" | "0" | "N" if label.contains("作废") => continue,
                "否" | "0" | "N" if label.contains("过账") || label.contains("记账") => {
                    reason = Some("未过账")
                }
                "是" | "1" | "Y" if label.contains("过账") || label.contains("记账") => {
                    posted = true
                }
                _ => unknown = true,
            }
        }
    }
    if posted && reason.is_some() {
        Some("状态冲突")
    } else if unknown {
        Some("状态待核")
    } else {
        reason
    }
}

pub fn stage(
    c: &Connection,
    s: &Sheet,
    card: &Card,
    src: i64,
    org: &mut String,
    book: &mut String,
    mut diagnostics: Option<&mut Card>,
) -> Result<()> {
    ensure!(
        card.fields.len() == card.labels.len()
            && card.header > 0
            && card.header <= s.rows.len()
            && (1..=8).contains(&card.depth),
        "原表映射缺失"
    );
    let mut map = HashMap::new();
    let dims = aux_columns(card);
    let mut status = vec![];
    for (i, key) in card.fields.iter().enumerate() {
        if key.starts_with("维度:") {
            continue;
        } else if key == "状态" {
            status.push(i)
        } else if !key.is_empty() {
            let old = map.insert(key.as_str(), i);
            ensure!(
                old.is_none() || matches!(key.as_str(), "公司" | "账簿" | "辅助"),
                "多个{key}列，请只保留一个对应列"
            )
        }
    }
    let detail = matches!(card.kind.as_str(), "J" | "A");
    ensure!(map.contains_key("科目编码"), "缺少科目编码");
    ensure!(
        if detail {
            map.contains_key("借")
                || map.contains_key("贷")
                || map.contains_key("金额") && map.contains_key("方向")
        } else {
            map.keys()
                .any(|s| s.starts_with(['期', '年', '累']) || matches!(*s, "借" | "贷"))
        },
        "请指定本位币借贷金额或方向和金额"
    );
    single(org, &card.org)?;
    single(book, &card.book)?;
    let both = !detail && map.contains_key("借") && map.contains_key("累计借");
    let mut insert=c.prepare("INSERT INTO stage(k,p,firstp,cover,day,word,no,v,code,name,memo,dr,cr,opening,closing,dims,qty,unit,price,fx,enabled,src,line,ref,main,party,extra,rawp,included,by_level,top_code,top_name,pairs,preferred,preference_rank) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")?;
    let mut bad = c.prepare("INSERT OR IGNORE INTO excluded VALUES(?,?,?,?,?,?)")?;
    let mut merged = HashMap::new();
    for &(r, j, b, k) in &s.merges {
        if j == k
            && r + 1 >= card.header + card.depth
            && card.fields.get(j).is_some_and(|f| {
                matches!(
                    f.as_str(),
                    "日期" | "凭证号" | "凭证字" | "年度" | "期间" | "科目编码" | "科目名称"
                )
            })
        {
            for y in r + 1..=b.min(s.rows.len().saturating_sub(1)) {
                merged.insert((y, j), r);
            }
        }
    }
    let start = card.header + card.depth - 1;
    // 只在整表能区分主辅时使用级次，绝不逐行回退。
    let by_level = card.kind == "B"
        && if let Some(h) = &s.handoff {
            h.meta["主辅判定"] == "行标识"
        } else {
            map.get("科目级次").is_some_and(|&j| {
                let mut seen = [false; 2];
                for (i, row) in s.rows.iter().enumerate().skip(start) {
                    if super::mapping::skip(s, card, i) || row.iter().all(|v| v.trim().is_empty()) {
                        continue;
                    }
                    seen[usize::from(row.get(j).is_some_and(|x| !x.trim().is_empty()))] = true;
                    if seen == [true, true] {
                        return true;
                    }
                }
                false
            })
        };
    ensure!(
        !by_level || map.contains_key("科目级次"),
        "账表说明要求科目级次列"
    );
    let legacy = card.labels.iter().any(|k| k == "辅助核算编码")
        && card.labels.iter().any(|k| k == "辅助核算名称");
    let signed = signed_columns(s, card);
    let undated = format!("无期间:{}/{}", s.file, s.sheet);
    let mut conflicts = vec![];
    let mut precision = false;
    let parse_rows = |indices: &[usize]| -> Result<_> {
        let mut found = String::new();
        let mut ledger = String::new();
        let mut parsed = Vec::with_capacity(indices.len());
        let mut last_code = String::new();
        let mut skipped = vec![];
        for &i in indices {
            let row = &s.rows[i];
            let cell = |j: usize| {
                let raw = row.get(j).map(|v| v.trim()).unwrap_or("");
                if !raw.is_empty() || merged.is_empty() {
                    return raw;
                }
                merged
                    .get(&(i, j))
                    .and_then(|r| s.rows.get(*r)?.get(j))
                    .map(|v| v.trim())
                    .unwrap_or("")
            };
            let get = |key: &str| map.get(key).map(|&j| cell(j)).unwrap_or("");
            if super::mapping::skip(s, card, i) {
                if row.iter().any(|v| !v.trim().is_empty()) {
                    skipped.push(i + 1);
                }
                continue;
            }
            let mut code = get("科目编码");
            for (j, key) in card.fields.iter().enumerate() {
                if key == "公司" {
                    single(&mut found, cell(j))?
                }
                if key == "账簿" {
                    single(&mut ledger, cell(j))?
                }
            }
            let mut parse = || -> Result<String> {
                let (mut values, mut pairs, hint) = parse_aux(&dims, cell, get("类别"));
                let origin = s.handoff.as_ref().and_then(|h| h.origins.get(&i));
                if let Some(raw) = origin.filter(|o| !o.labels.is_empty()) {
                    let mut original: BTreeMap<String,[String;2]> = if pairs.is_empty() {
                        BTreeMap::new()
                    } else {
                        serde_json::from_str(&pairs)?
                    };
                    for (old, new) in &raw.labels {
                        ensure!(!values.contains_key(new), "辅助对应列重复");
                        // 标记只参与组合比对。确有占位的空槽没有真实姓名或编码。
                        if !values.contains_key(old) && raw.marks.contains_key(old) {
                            continue;
                        }
                        let v = values.remove(old).context("辅助原貌的对应列没有值")?;
                        let pair = original.remove(old).context("辅助原貌缺少对应列")?;
                        if let Some(mark) = raw.marks.get(old) {
                            ensure!(mark.iter().zip(&pair).all(|(m,v)|m.is_empty() || v.is_empty()), "辅助占位与原值冲突");
                        }
                        values.insert(new.clone(), v);
                        original.insert(new.clone(),pair);
                    }
                    if !original.is_empty() {
                        pairs=serde_json::to_string(&original)?;
                    }
                }
                if code.is_empty() && !detail && !values.is_empty() {
                    code = &last_code
                }
                if code.is_empty()
                    && get("凭证号").is_empty()
                    && !map.iter().any(|(k, &j)| {
                        let field = k
                            .strip_prefix("期初")
                            .or_else(|| k.strip_prefix("年初"))
                            .or_else(|| k.strip_prefix("期末"))
                            .or_else(|| k.strip_prefix("累计"))
                            .unwrap_or(k);
                        matches!(field, "借" | "贷" | "金额") && !matches!(cell(j), "" | "-" | "—")
                    })
                {
                    return Ok(Default::default());
                }
                ensure!(!code.is_empty(), "缺少科目编码");
                let day = date(get("日期"))?;
                let mut clash = false;
                let mut accounting_key = None;
                let interval = if !detail && !get("期间").is_empty() {
                    super::matching::range(get("期间"))
                } else {
                    None
                };
                let (p, rawp) = if let Some((_, end)) = &interval {
                    period(end, get("年度"), "", "")?
                } else if get("期间").is_empty()
                    && get("年度").is_empty()
                    && day.is_empty()
                    && card.period.trim().is_empty()
                {
                    (0, undated.clone())
                } else if detail && !day.is_empty() {
                    let actual = period("", "", &day, "")?;
                    let given = period(get("期间"), "", &day, &card.period);
                    let adjustment = given.as_ref().is_ok_and(|(n, _)| n % 100 > 12);
                    clash = !get("年度").is_empty()
                        && get("年度").trim_end_matches('年') != &day[..4]
                        || given.as_ref().map_or(true, |(n, _)| {
                            n / 100 != actual.0 / 100 || !adjustment && *n != actual.0
                        });
                    if clash {
                        accounting_key = Some((get("年度"), get("期间")));
                    }
                    if adjustment {
                        given?
                    } else {
                        actual
                    }
                } else {
                    period(get("期间"), get("年度"), &day, &card.period)?
                };
                let p = if detail && rawp.len() == 4 && day.is_empty() {
                    0
                } else {
                    p
                };
                if let Some(h) = s.handoff.as_ref().filter(|_| !clash && p > 0) {
                    let year = &h.meta["年度"];
                    ensure!(
                        year.is_empty() || year.contains(&(p / 100).to_string()),
                        "年度与账表说明不符"
                    );
                    if detail {
                        let (lo, hi) = (&h.meta["起始期间"], &h.meta["截止期间"]);
                        ensure!(
                            p%100>12 || lo.is_empty() || (&p.to_string() >= lo && &p.to_string() <= hi),
                            "期间与账表说明不符"
                        );
                        if p % 100 > 12 {
                            let range = &h.meta["调整期范围"];
                            ensure!(
                                h.meta["含调整期"] == "是"
                                    && range.split(',').any(|s| s == rawp || (p%100<99 && s==p.to_string())
                                        || rawp.strip_prefix(&format!("{}-", p / 100)) == Some(s)
                                        || rawp.split_once('-').is_some_and(|(y,k)| s.strip_prefix(y)==Some(k))),
                                "调整期与账表说明不符"
                            );
                        }
                    }
                }
                let month = p % 100;
                let (cover, included) = if !detail && month == 12 {
                    coverage(p, &card.cover)?
                } else {
                    (p, "[]".to_owned())
                };
                let word = get("凭证字");
                let no = get("凭证号");
                let v = if detail {
                    if no.is_empty() {
                        serde_json::to_string(&(&rawp, word, no, &s.file, &s.sheet, i + 1, src))?
                    } else if let Some((year, original)) = accounting_key {
                        serde_json::to_string(&(p, word, no, year, original))?
                    } else if rawp.contains('-') || p == 0 || rawp.len() == 4 {
                        serde_json::to_string(&(&rawp, word, no))?
                    } else {
                        serde_json::to_string(&(p, word, no))?
                    }
                } else {
                    String::new()
                };
                let excluded = if detail {
                    status_reason(status.iter().map(|&j| (card.labels[j].as_str(), cell(j))))
                } else {
                    None
                };
                let high_precision = |v: &str| {
                    v.split_once('.')
                        .is_some_and(|(_, f)| f.bytes().filter(u8::is_ascii_digit).count() > 4)
                };
                let precise = map.iter().any(|(k, j)| {
                    (k.ends_with("借") || k.ends_with("贷") || k.ends_with("金额"))
                        && high_precision(cell(*j))
                });
                ensure!(s.handoff.is_none() || !precise,"科目 {} 原始金额超过四位小数，不能无损入库",get("科目编码"));
                let amt = |key: &str| amount(get(key));
                let pair = |l: &str, r: &str| -> Result<_> { Ok((amt(l)?, amt(r)?)) };
                let side = direction(get("方向"))?;
                let (mut dr, mut cr) = if card.cumulative && map.contains_key("累计借") {
                    pair("累计借", "累计贷")?
                } else {
                    pair("借", "贷")?
                };
                if dr.is_none() && cr.is_none() {
                    if let Some(a) = amt("金额")? {
                        match side {
                            Some(1) => dr = Some(a),
                            Some(-1) => cr = Some(a),
                            Some(0) if a == 0 => (dr, cr) = (Some(0), Some(0)),
                            _ => bail!("金额缺少明确借贷方向"),
                        }
                    }
                }
                let bal = |prefix: &str| signed_balance(&get, prefix, &signed);
                let closing = bal("期末")?;
                let opening = if card.cumulative && both {
                    bal("年初")?
                } else if card.cumulative {
                    bal("年初")?.or(bal("期初")?)
                } else {
                    bal("期初")?.or(if month == 1 { bal("年初")? } else { None })
                };
                let k = if card.kind == "B"
                    && if let Some(h)=&s.handoff {
                        h.identities.get(i).context("缺少余额行标识")?[0]!="科目汇总"
                    } else if by_level {
                        get("科目级次").is_empty()
                    } else {
                        !values.is_empty()
                    } {
                    "H"
                } else {
                    &card.kind
                };
                let annual = rawp.len() == 4;
                let mut first = if p > 0 && (card.cumulative || annual) {
                    p - month + 1
                } else {
                    p
                };
                if let Some((start, _)) = interval {
                    first = start.parse()?;
                } else if !detail && rawp == card.period && get("期间").is_empty() {
                    if let Ok(start) = card.start_period.parse::<i64>() {
                        if start / 100 == p / 100 && start <= p && (!both || !card.cumulative) {
                            first = start;
                        }
                    }
                }
                let fx = ["币种", "原币借", "原币贷", "汇率"]
                    .into_iter()
                    .filter(|k| !get(k).is_empty())
                    .map(|k| format!("{k}:{}", get(k)))
                    .collect::<Vec<_>>()
                    .join(" ");
                let mut parts = values.iter()
                    .map(|(k, v)| format!("{k}:{}", super::dims::encode(v)))
                    .collect::<Vec<_>>();
                if let Some(raw) = origin {
                    for (k,pair) in &raw.marks {
                        let label=raw.labels.get(k).unwrap_or(k);
                        parts.push(super::dims::missing(label,Some(pair)));
                    }
                    for k in &raw.empty {
                        ensure!(!values.contains_key(k),"辅助空列与原值冲突");
                        parts.push(super::dims::missing(k,None));
                    }
                    parts[values.len()..].sort();
                }
                let ds = parts.join("；");
                let second = if both && month > 1 && !annual && (first == p || card.cumulative) {
                    Some(if card.cumulative {
                        (p, bal("期初")?, amt("借")?, amt("贷")?)
                    } else {
                        (p - month + 1, bal("年初")?, amt("累计借")?, amt("累计贷")?)
                    })
                } else {
                    None
                };
                parsed.push((
                    i,
                    k,
                    p,
                    first,
                    cover,
                    day,
                    word,
                    no,
                    v,
                    code.to_owned(),
                    get("科目名称"),
                    get("摘要"),
                    dr,
                    cr,
                    opening,
                    closing,
                    ds,
                    get("数量"),
                    get("单位"),
                    get("单价"),
                    fx,
                    get("启用辅助"),
                    get("分录号"),
                    excluded,
                    second,
                    rawp,
                    included,
                    pairs,
                    get("一级编码"),
                    get("一级科目"),
                    get("科目级次"),
                    clash,
                    precise,
                    if let Some(h) = &s.handoff {
                        h.choices.get(code).map(|v| {
                            let key=origin.and_then(|raw|raw.labels.get(&v.0)).unwrap_or(&v.0);
                            (key.clone(), 3)
                        })
                    } else if legacy {
                        hint.map(|key| {
                            let rank = if matches!(key.as_str(), "主表项目" | "补充资料") {
                                0
                            } else {
                                2
                            };
                            (key, rank)
                        })
                        .or_else(|| {
                            let key = values.keys().next()?;
                            (k == "H"
                                && values.len() == 1
                                && !matches!(key.as_str(), "未拆分" | "主表项目" | "补充资料"))
                            .then(|| (key.clone(), 1))
                        })
                    } else {
                        None
                    },
                ));
                Ok(code.to_string())
            };
            let used = parse().with_context(|| format!("第 {} 行", i + 1))?;
            if !used.is_empty() {
                last_code = used;
            }
        }
        Ok((found, ledger, parsed, skipped))
    };
    let workers = crate::db::resources::budget().workers;
    let mut count = 0;
    // 余额表的辅助行可沿用前一科目，必须连续解析。凭证行分块解析后按来源顺序单线程写入。
    let step = if detail { workers * 4096 } else { s.rows.len() };
    for first in (start..s.rows.len()).step_by(step) {
        let ids = (first..(first + step).min(s.rows.len())).collect::<Vec<_>>();
        let parts = if detail {
            crate::db::resources::chunks(&ids, 2048, parse_rows)?
        } else {
            vec![parse_rows(&ids)?]
        };
        for (found, ledger, parsed, skipped) in parts {
            if let Some(d) = diagnostics.as_deref_mut() {
                d.skipped.extend(skipped);
            }
            single(org, &found)?;
            single(book, &ledger)?;
            count += parsed.len();
            for (
                i,
                k,
                p,
                first,
                cover,
                day,
                word,
                no,
                v,
                code,
                name,
                memo,
                dr,
                cr,
                opening,
                closing,
                ds,
                qty,
                unit,
                price,
                fx,
                enabled,
                reference,
                excluded,
                second,
                rawp,
                included,
                pairs,
                top_code,
                top_name,
                level,
                clash,
                precise,
                preferred,
            ) in parsed
            {
                if clash {
                    conflicts.push(i + 1);
                }
                precision |= precise;
                if let Some(reason) = excluded {
                    bad.execute(params![v, reason, src, i + 1, p, rawp])?;
                }
                let write_row = |insert: &mut rusqlite::Statement,
                                 first: i64,
                                 opening: Option<i64>,
                                 dr: Option<i64>,
                                 cr: Option<i64>|
                 -> Result<()> {
                    insert.execute(params![
                        k,
                        p,
                        first,
                        cover,
                        day,
                        word,
                        no,
                        v,
                        code,
                        name,
                        memo,
                        dr,
                        cr,
                        opening,
                        closing,
                        ds,
                        qty,
                        unit,
                        price,
                        fx,
                        enabled,
                        src,
                        i + 1,
                        reference,
                        "",
                        "",
                        if detail { "" } else { s.handoff.as_ref().map_or(level,|h|h.identities[i][2].as_str()) },
                        rawp,
                        included,
                        by_level,
                        top_code,
                        top_name,
                        pairs,
                        preferred.as_ref().map(|x| &x.0),
                        preferred.as_ref().map(|x| x.1)
                    ])?;
                    Ok(())
                };
                write_row(&mut insert, first, opening, dr, cr)?;
                if let Some((f, o, d, t)) = second {
                    write_row(&mut insert, f, o, d, t)?;
                }
            }
        }
    }
    if let Some(d) = diagnostics {
        d.date_conflicts = conflicts;
        if precision && !d.warning.contains("四位") {
            d.warning
                .push_str("原始金额和位数保存在来源行，计算按四位小数舍入。");
        }
    }
    ensure!(count > 0, "没有可导入的有效行，请核对工作表、期间和表头");
    Ok(())
}

fn direction(raw: &str) -> Result<Option<i64>> {
    match raw.trim() {
        "" => Ok(None),
        "借" | "借方" | "D" | "S" | "d" | "s" => Ok(Some(1)),
        "贷" | "贷方" | "C" | "H" | "c" | "h" => Ok(Some(-1)),
        "平" | "0" => Ok(Some(0)),
        _ => bail!("无法识别借贷方向，请核实方向列"),
    }
}

// 整列比较两种口径，勾稽相同才用贷方负数分布决定。借贷双栏不变。
pub(crate) fn signed_columns(s: &Sheet, card: &Card) -> [bool; 3] {
    let prefixes = ["年初", "期初", "期末"];
    let mut votes = [0i64; 3];
    let mut scores = [0i64; 8];
    if !card.fields.iter().any(|f| f.ends_with("方向"))
        || !card
            .fields
            .iter()
            .any(|f| prefixes.iter().any(|p| f == &format!("{p}金额")))
    {
        return [false; 3];
    }
    let both = card.fields.iter().any(|k| k == "借") && card.fields.iter().any(|k| k == "累计借");
    for (i, row) in s.rows.iter().enumerate().skip(card.header + card.depth - 1) {
        if super::mapping::skip(s, card, i) {
            continue;
        }
        let get = |k: &str| {
            card.fields
                .iter()
                .position(|x| x == k)
                .and_then(|j| row.get(j))
                .map_or("", String::as_str)
        };
        let values = prefixes.map(|p| {
            [false, true].map(|signed| signed_balance(get, p, &[signed; 3]).ok().flatten())
        });
        for (j, [directed, raw]) in values.iter().enumerate() {
            if directed != raw {
                votes[j] += if *raw < Some(0) { 1 } else { -1 };
            }
        }
        for (j, pref) in [(0, "累计"), (1, "")] {
            let amt = |k: &str| amount(get(&format!("{pref}{k}"))).ok().flatten();
            let (d, t) = (amt("借"), amt("贷"));
            if d.is_none() && t.is_none() {
                continue;
            }
            let change = i128::from(d.unwrap_or(0)) - i128::from(t.unwrap_or(0));
            let start = if values[j][0].is_none() && !both {
                1 - j
            } else {
                j
            };
            for (mask, score) in scores.iter_mut().enumerate() {
                if let (Some(a), Some(b)) =
                    (values[start][(mask >> start) & 1], values[2][mask >> 2])
                {
                    *score += i64::from(i128::from(a) + change == i128::from(b));
                }
            }
        }
    }
    let mask = (0..8)
        .max_by_key(|&m| {
            (
                scores[m],
                (0..3)
                    .filter(|i| m & (1 << i) != 0)
                    .map(|i| votes[i])
                    .sum::<i64>(),
                std::cmp::Reverse(m),
            )
        })
        .unwrap();
    [1, 2, 4].map(|b| mask & b != 0)
}

pub(crate) fn signed_balance<'a>(
    get: impl Fn(&str) -> &'a str,
    prefix: &str,
    signed: &[bool; 3],
) -> Result<Option<i64>> {
    let amt = |key: &str| amount(get(key));
    let pair = |l: &str, r: &str| -> Result<_> { Ok((amt(l)?, amt(r)?)) };
    let dir = get(&format!("{prefix}方向")).trim();
    let sign = direction(if dir.is_empty() { get("方向") } else { dir })?;
    let (a, b) = pair(&format!("{prefix}借"), &format!("{prefix}贷"))?;
    if a.is_some() || b.is_some() {
        return Ok(Some(
            a.unwrap_or(0)
                .checked_sub(b.unwrap_or(0))
                .context("余额超限")?,
        ));
    }
    let Some(v) = amt(&format!("{prefix}金额"))? else {
        return Ok(None);
    };
    ensure!(
        sign != Some(0) || v == 0,
        "{prefix}方向为平但余额非零，请核实"
    );
    if signed[match prefix {
        "年初" => 0,
        "期初" => 1,
        _ => 2,
    }] {
        return Ok(Some(v));
    }
    // 未提供方向时保留原表的带符号金额。
    Ok(Some(v.checked_mul(sign.unwrap_or(1)).context("余额超限")?))
}
