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
    ensure!(n <= i64::MAX as i128, "金额超限");
    Ok(Some(if negative { -(n as i64) } else { n as i64 }))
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
pub(super) const MISSING: &str =
    "缺少期间，请填写 6 位年月，例如 202512。调整期写 2025-13 或 2025-AA";
fn period(raw: &str, year: &str, day: &str, manual: &str) -> Result<(i64, String)> {
    if raw.is_empty() && day.is_empty() {
        let input = manual.trim();
        ensure!(
            input.len() > 4 && (!input.bytes().all(|b| b.is_ascii_digit()) || input.len() == 6),
            "{MISSING}"
        );
    }
    let raw = if raw.is_empty() {
        // 常规账表可能跨月，文件名里的普通月份不能覆盖每行实际日期。
        if day.is_empty()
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
    let pairs: Vec<_> = dims.split('；').filter_map(|x| x.split_once(':')).collect();
    choose(code, name, &pairs, rule, types)
}

// 预览用维度名代替对象值，避免客户和项目同名时反推错列。
pub(super) fn automatic(code: &str, name: &str, dims: &str, types: usize) -> String {
    let keys: Vec<_> = dims
        .split('；')
        .filter_map(|x| x.split_once(':').map(|(k, _)| (k, k)))
        .collect();
    choose(code, name, &keys, "", types).0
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
    let spec = &RULES[code];
    let party = |s: &str| {
        [
            "客户",
            "供应商",
            "个人",
            "员工",
            "职员",
            "往来单位",
            "客商",
            "往来对象",
            "往来个人",
        ]
        .iter()
        .any(|k| s.contains(k))
    };
    let nature = if !rule.is_empty() {
        rule
    } else if let Some(k) = spec[1].as_str() {
        k
    } else if ["应收", "应付", "预收", "预付", "往来"]
        .iter()
        .any(|k| name.contains(k))
        || ["1122", "1123", "1221", "2202", "2203", "2241"]
            .iter()
            .any(|s| code.starts_with(s))
    {
        "往来单位或个人"
    } else if name.contains("银行存款") || code.starts_with("1002") {
        "银行账户"
    } else if name.contains("长期借款") || code.starts_with("2501") {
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
fn parse_aux<'a>(
    card: &Card,
    dims: &[(&str, usize)],
    cell: impl Fn(usize) -> &'a str,
    category: &str,
) -> BTreeMap<String, String> {
    let mut pairs = BTreeMap::<String, [&str; 2]>::new();
    let mut generic = vec![];
    let mut common = [""; 2];
    for (key, j) in dims.iter().copied().chain(
        card.fields
            .iter()
            .enumerate()
            .filter(|(_, f)| *f == "辅助")
            .map(|(i, _)| ("", i)),
    ) {
        let label = &card.labels[j];
        let v = cell(j);
        if v.is_empty() {
            continue;
        }
        let base = label.split('#').next().unwrap_or(label);
        let code = base.ends_with("编码") || base.ends_with("代码") || base.ends_with("编号");
        let ix = usize::from(!code);
        if key.is_empty() {
            if (code || base.ends_with("名称")) && common[ix].is_empty() {
                common[ix] = v;
            } else {
                generic.push(v)
            }
            continue;
        }
        let k = super::mapping::dimension(label, key);
        let mut n = 1;
        loop {
            let name = if n == 1 { k.into() } else { format!("{k}#{n}") };
            let pair = pairs.entry(name).or_default();
            if pair[ix].is_empty() {
                pair[ix] = v;
                break;
            }
            n += 1
        }
    }
    let join = |p: [&str; 2]| format!("{} {}", p[0], p[1]).trim().to_owned();
    let mut values = BTreeMap::new();
    if common != ["", ""] {
        let mut hits = pairs.iter_mut().filter(|(k, p)| {
            (category.is_empty() || *k == category)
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
    values
}

pub fn stage(
    c: &Connection,
    s: &Sheet,
    card: &Card,
    src: i64,
    org: &mut String,
    book: &mut String,
    mut probe: Option<&mut super::matching::Totals>,
) -> Result<()> {
    ensure!(
        card.fields.len() == card.labels.len()
            && card.header > 0
            && card.header <= s.rows.len()
            && (1..=8).contains(&card.depth),
        "原表映射缺失"
    );
    let mut map = HashMap::new();
    let mut dims = vec![];
    let mut status = vec![];
    for (i, key) in card.fields.iter().enumerate() {
        if let Some(k) = key.strip_prefix("维度:") {
            dims.push((k, i))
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
    ensure!(
        map.contains_key("科目编码") && (!detail || map.contains_key("凭证号")),
        "缺少科目编码或凭证号"
    );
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
    let mut insert=c.prepare("INSERT INTO stage(k,p,firstp,cover,day,word,no,v,code,name,memo,dr,cr,opening,closing,dims,qty,unit,price,fx,enabled,src,line,ref,main,party,extra,rawp,included) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")?;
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
    let probing = probe.is_some();
    let mut auxiliary = super::matching::Totals::new();
    let parse_rows = |indices: &[usize]| -> Result<_> {
        let mut found = String::new();
        let mut ledger = String::new();
        let mut parsed = Vec::with_capacity(indices.len());
        let mut last_code = String::new();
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
                let mut excluded = None;
                let values = parse_aux(card, &dims, cell, get("类别"));
                if code.is_empty() && !detail && !values.is_empty() {
                    code = &last_code
                }
                if code.is_empty()
                    && ["借", "贷", "金额", "期末金额", "期初金额", "凭证号"]
                        .iter()
                        .all(|k| get(k).is_empty())
                {
                    return Ok(Default::default());
                }
                ensure!(!code.is_empty(), "缺少科目编码");
                let day = date(get("日期"))?;
                let (p, rawp) = if probing {
                    (0, String::new())
                } else {
                    period(get("期间"), get("年度"), &day, &card.period)?
                };
                ensure!(
                    day.is_empty() || day.get(..4).and_then(|s| s.parse().ok()) == Some(p / 100),
                    "记账日期与会计年度不一致，请核实期间列"
                );
                let month = p % 100;
                let (cover, included) = if !detail && month == 12 {
                    coverage(p, &card.cover)?
                } else {
                    (p, "[]".to_owned())
                };
                let word = get("凭证字");
                let no = get("凭证号");
                ensure!(!detail || !no.is_empty(), "缺少凭证号，无法确认续行归属");
                let v = if detail {
                    if rawp.contains('-') {
                        serde_json::to_string(&(&rawp, word, no))?
                    } else {
                        serde_json::to_string(&(p, word, no))?
                    }
                } else {
                    String::new()
                };
                for &j in &status {
                    let st = cell(j);
                    let label = &card.labels[j];
                    if let Some(reason) = ["作废", "未过账", "暂存", "未记账", "草稿"]
                        .into_iter()
                        .find(|x| st.contains(x) && (*x != "作废" || !st.contains("未作废")))
                        .or_else(|| {
                            if label.contains("作废") && matches!(st, "是" | "1" | "Y") {
                                Some("作废")
                            } else if label.contains("过账") && matches!(st, "否" | "0" | "N") {
                                Some("未过账")
                            } else {
                                None
                            }
                        })
                    {
                        if detail {
                            excluded.get_or_insert(reason);
                        }
                    }
                }
                let amt = |key: &str| amount(get(key));
                let pair = |l: &str, r: &str| -> Result<_> { Ok((amt(l)?, amt(r)?)) };
                let (mut dr, mut cr) = if card.cumulative && map.contains_key("累计借") {
                    pair("累计借", "累计贷")?
                } else {
                    pair("借", "贷")?
                };
                if dr.is_none() && cr.is_none() {
                    if let Some(a) = amt("金额")? {
                        match get("方向") {
                            "借" | "借方" | "D" | "S" => dr = Some(a),
                            "贷" | "贷方" | "C" | "H" => cr = Some(a),
                            _ => bail!("金额缺少明确借贷方向"),
                        }
                    }
                }
                let bal = |prefix: &str| signed_balance(&get, prefix);
                let closing = bal("期末")?;
                let opening = if card.cumulative && both {
                    bal("年初")?
                } else if card.cumulative {
                    bal("年初")?.or(bal("期初")?)
                } else {
                    bal("期初")?.or(if month == 1 { bal("年初")? } else { None })
                };
                if detail
                    && dr.is_none()
                    && cr.is_none()
                    && get("数量").is_empty()
                    && status.is_empty()
                {
                    bail!("本位币借贷金额为空，请检查映射或补录明确的零值")
                }
                let k = if card.kind == "B" && !values.is_empty() {
                    "H"
                } else {
                    &card.kind
                };
                let first = if card.cumulative { p - month + 1 } else { p };
                let fx = ["币种", "原币借", "原币贷", "汇率"]
                    .into_iter()
                    .filter(|k| !get(k).is_empty())
                    .map(|k| format!("{k}:{}", get(k)))
                    .collect::<Vec<_>>()
                    .join(" ");
                let ds = values
                    .iter()
                    .map(|(k, v)| format!("{k}:{v}"))
                    .collect::<Vec<_>>()
                    .join("；");
                let second = if both && month > 1 && !probing {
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
                ));
                Ok(code.to_string())
            };
            let used = parse().with_context(|| format!("第 {} 行", i + 1))?;
            if !used.is_empty() {
                last_code = used;
            }
        }
        Ok((found, ledger, parsed))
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
        for (found, ledger, parsed) in parts {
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
            ) in parsed
            {
                if let Some(totals) = probe.as_deref_mut() {
                    let target = if k == "H" && !ds.is_empty() {
                        &mut auxiliary
                    } else {
                        totals
                    };
                    super::matching::add(target, code, dr.unwrap_or(0), cr.unwrap_or(0));
                    continue;
                }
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
                        "",
                        rawp,
                        included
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
    // 配期时同码科目行已包含辅助明细，只有缺少科目行才用明细合计，不能覆盖明确的零。
    if let Some(totals) = probe {
        for (code, amount) in auxiliary {
            // 独立辅助表里空维度的行也可能是真实发生。未核平时照原表相加。
            if card.kind == "H" {
                let subtotal = totals.entry(code).or_default();
                if *subtotal != amount {
                    subtotal.0 += amount.0;
                    subtotal.1 += amount.1;
                }
            } else {
                totals.entry(code).or_insert(amount);
            }
        }
    }
    ensure!(count > 0, "没有可导入的有效行，请核对工作表、期间和表头");
    Ok(())
}

pub(crate) fn signed_balance<'a>(
    get: impl Fn(&str) -> &'a str,
    prefix: &str,
) -> Result<Option<i64>> {
    let amt = |key: &str| amount(get(key));
    let pair = |l: &str, r: &str| -> Result<_> { Ok((amt(l)?, amt(r)?)) };
    let (a, b) = pair(&format!("{prefix}借"), &format!("{prefix}贷"))?;
    if a.is_some() || b.is_some() {
        return Ok(Some(
            a.unwrap_or(0)
                .checked_sub(b.unwrap_or(0))
                .context("余额超限")?,
        ));
    }
    let dir = get(&format!("{prefix}方向"));
    let sign = if dir.starts_with('贷') || dir.is_empty() && get("方向").starts_with('贷') {
        -1
    } else {
        1
    };
    Ok(amt(&format!("{prefix}金额"))?.map(|v| v * sign))
}
