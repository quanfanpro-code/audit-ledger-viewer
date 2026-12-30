use super::{Card, Sheet};
use regex::Regex;
use std::{collections::BTreeSet, sync::LazyLock};

// 只读这张表自身的日期依据。连续数字必须完整匹配，防止从主体编号截出年月。
pub(super) fn range(title: &str) -> Option<(String, String)> {
    static RANGE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?:^|[^0-9])((?:19|20|21)[0-9]{2})[年./\- ]?([01]?[0-9])[月期]?\s*(?:至|到|~|～|—|-)\s*(?:((?:19|20|21)[0-9]{2})[年./\- ]?)?([01]?[0-9])(?:[月期]|[^0-9]|$)"
    ).unwrap()
    });
    let m = RANGE.captures(title)?;
    // YYYY-MM-DD 表示日期，不能把日号当作截止月份。
    if m[0].contains(&format!("{}-{}-{}", &m[1], &m[2], &m[4])) && !m[0].contains(['月', '期']) {
        return None;
    }
    let lo = m[2].parse::<u8>().ok()?;
    let hi = m[4].parse::<u8>().ok()?;
    if !(1..=12).contains(&lo)
        || !(lo..=12).contains(&hi)
        || m.get(3).is_some_and(|y| y.as_str() != &m[1])
    {
        return None;
    }
    Some((format!("{}{:02}", &m[1], lo), format!("{}{:02}", &m[1], hi)))
}

pub fn identify(s: &Sheet, title: &str, card: &mut Card) {
    static MONTH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?:^|[^0-9])((?:19|20|21)[0-9]{2})(?:[年./\- ]([0-9]{1,2})|([0-9]{2}))(?:月|期|[^0-9]|$)"
    ).unwrap()
    });
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new("[0-9]+").unwrap());
    static ADJUST: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?:^|[^0-9])((?:19|20|21)[0-9]{2})[年\- ]?(年末调整|调整期|(?i:ADJ)|[A-Za-z][A-Za-z0-9]*期|[0-9]{3,}期)(?:期|[^0-9a-zA-Z]|$)"
    ).unwrap()
    });
    let years = NUMBER
        .find_iter(title)
        .map(|m| m.as_str())
        .filter(|v| v.len() == 4 && matches!(v.parse::<u32>(), Ok(1900..=2199)))
        .collect::<BTreeSet<_>>();
    if years.len() == 1 {
        card.year = years.first().unwrap().to_string();
    }
    let mut origin = "原表标题或文件名";
    let mut interval = range(title);
    if interval.is_none()
        && s.trace
            .first()
            .and_then(|r| r.get(9))
            .is_some_and(|v| v == "源文件")
    {
        let files = s
            .trace
            .iter()
            .skip(1)
            .filter_map(|r| r.get(9))
            .filter(|v| !v.is_empty())
            .collect::<BTreeSet<_>>();
        let ranges = files.iter().map(|v| range(v)).collect::<BTreeSet<_>>();
        if ranges.len() == 1 {
            interval = ranges
                .into_iter()
                .next()
                .flatten()
                .filter(|(lo, _)| card.year.is_empty() || lo.starts_with(&card.year));
            if interval.is_some() {
                origin = "原始辅助余额的源文件列";
            }
        }
    }
    if let Some((start, end)) = interval {
        card.year_start = start.ends_with("01");
        card.matched = format!("{origin} {start} 至 {end}");
        card.start_period = start;
        card.period = end;
    } else if let Some(m) = ADJUST.captures(title) {
        card.period = format!("{}-{}", &m[1], &m[2]);
    } else if title
        .split(['｜', ' ', '.', '-'])
        .any(|v| matches!(v, "年末调整" | "调整期"))
    {
        let tag = if title.contains("年末调整") {
            "年末调整"
        } else {
            "调整期"
        };
        card.period = if card.year.is_empty() {
            tag.into()
        } else {
            format!("{}-{tag}", card.year)
        };
    } else {
        let months = MONTH
            .captures_iter(title)
            .filter_map(|m| {
                let n = m.get(2).or_else(|| m.get(3))?.as_str().parse::<u8>().ok()?;
                (1..=13).contains(&n).then(|| format!("{}{:02}", &m[1], n))
            })
            .collect::<BTreeSet<_>>();
        if months.len() == 1 {
            card.period = months.first().unwrap().clone();
        } else if months.is_empty() {
            card.period = card.year.clone();
        }
    }
    if card.matched.is_empty() && !card.period.is_empty() {
        card.matched = format!("{origin} {}", card.period);
    }
}
