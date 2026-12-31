use std::borrow::Cow;

// v7 仍用中文分号分项。先拆组合列，再编码单值，反斜杠和普通旧值不变。
const ESC: char = '\u{e000}';

pub fn encode(value: &str) -> Cow<'_, str> {
    if !value.contains([ESC, '；']) {
        return Cow::Borrowed(value);
    }
    Cow::Owned(value.replace(ESC, "\u{e000}0").replace('；', "\u{e000}1"))
}

pub fn decode(value: &str) -> Cow<'_, str> {
    if !value.contains(ESC) {
        return Cow::Borrowed(value);
    }
    Cow::Owned(
        value
            .replace("\u{e000}2", "")
            .replace("\u{e000}1", "；")
            .replace("\u{e000}0", "\u{e000}"),
    )
}

// 内部键在拆项和比较时始终保留编码，只在交付单值或展示文本时还原。
// 原貌标记没有“键:值”中的冒号，参与完整组合比对，不作为客户或项目取数。
pub fn missing(key: &str, mark: Option<&[String; 2]>) -> String {
    let label = match mark {
        Some([code,name]) => format!("{key}（占位编码 {code}，名称 {name}）"),
        None => format!("{key}（空）"),
    };
    format!("{ESC}2{}", encode(&label.replace(':', "：")))
}

// 空列和占位已经排在所有真实维度之后，必须完全一致才能按部分维度归集。
pub fn same_marks(a: &str, b: &str) -> bool {
    let tail = |s: &str| s.find("\u{e000}2").unwrap_or(s.len());
    a[tail(a)..] == b[tail(b)..]
}

pub fn parts(raw: &str) -> impl Iterator<Item = &str> {
    raw.split('；')
}

pub fn sql_text(expr: &str) -> String {
    format!("replace(replace(replace({expr},'{ESC}2',''),'{ESC}1','；'),'{ESC}0','{ESC}')")
}

pub fn unparsed(raw: &str, part: &str) -> bool {
    if part == "未拆分:未列明辅助项目" {
        return false;
    }
    let Some((key, _)) = part.split_once(':') else {
        return false;
    };
    // 同名冲突时导入器还会逐次添加“原文”前缀。
    let base = key.trim_start_matches("原文");
    base == "未拆分"
        || base != key
            && (base
                .rsplit_once('#')
                .is_some_and(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                || parts(raw).any(|s| s.split_once(':').is_some_and(|(k, _)| k == base)))
}
