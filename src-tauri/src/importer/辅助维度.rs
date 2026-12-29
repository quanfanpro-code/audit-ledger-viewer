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
            .replace("\u{e000}1", "；")
            .replace("\u{e000}0", "\u{e000}"),
    )
}

// 内部键在拆项和比较时始终保留编码，只在交付单值或展示文本时还原。
pub fn parts(raw: &str) -> impl Iterator<Item = &str> {
    raw.split('；')
}

pub fn sql_text(expr: &str) -> String {
    format!("replace(replace({expr},'{ESC}1','；'),'{ESC}0','{ESC}')")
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
