// 往来科目识别 — 移植自 current_accounts.py 的识别规则。
// 八类往来科目按“名称优先、编码辅助”识别；排除坏账与减值准备；
// 应收票据按开关单列；暂估往来识别归属待用户确认。

use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

pub const CATEGORIES: [(&str, &str, bool); 8] = [
    ("应收账款", "1122", true),
    ("预付账款", "1123", true),
    ("其他应收款", "1221", true),
    ("合同资产", "1486", true),
    ("应付账款", "2202", false),
    ("预收账款", "2203", false),
    ("其他应付款", "2241", false),
    ("合同负债", "2204", false),
];
pub const BILL_CODE: &str = "1121";
pub const EXCLUDED: [&str; 3] = ["坏账准备", "减值准备", "减值损失"];
pub const BLANK_DETAIL: &str = "（未填明细）";
/// 无辅助独立末级的稳定匿名标识前缀；带此前缀者不得当作真实客商参与转户、暂估承接、对抵或票据。
pub const NO_AUX_PREFIX: &str = "无辅助 · ";

/// 是否为匿名占位分户（未填明细、空白或“无辅助 · 原科目”）；真实客商名不采用该保留前缀。
pub fn is_anonymous_unit(unit: &str) -> bool {
    let t = unit.trim();
    t.is_empty() || t == BLANK_DETAIL || t.starts_with(NO_AUX_PREFIX)
}

/// 仅有项目、部门等辅助维度时保留原貌，不能凭维度同名跨户结算。
pub(super) fn non_party_dimensions(unit: &str) -> bool {
    !unit.starts_with("实名 · ") && unit.contains(':') && !unit.split('；').any(|part| {
        part.split_once(':').is_some_and(|(kind, value)| super::data::is_party_kind(kind) && !value.trim().is_empty())
    })
}

pub fn is_settlement_party(unit: &str) -> bool {
    !is_anonymous_unit(unit) && !non_party_dimensions(unit)
}

/// 归一编码：去掉“1122.0”这类尾巴。
pub fn code_text(v: &str) -> String {
    let t = v.trim();
    if let Some(head) = t.strip_suffix(".0") {
        if head.bytes().all(|c| c.is_ascii_digit()) && !head.is_empty() {
            return head.to_owned();
        }
    }
    t.to_owned()
}

#[cfg(test)]
pub fn category_of(code: &str, name: &str) -> Option<(&'static str, &'static str, bool)> {
    CATEGORIES.iter().copied().find(|(n, c, _)| name.contains(n) || code.starts_with(c))
}

/// 名称优先、编码辅助。返回 (类别, 依据)。
pub fn classify(code: &str, name: &str) -> Option<(String, String)> {
    if EXCLUDED.iter().any(|t| name.contains(t)) {
        return None; // 坏账或减值准备排除
    }
    if let Some((n, _, _)) = CATEGORIES.iter().copied().find(|(n, _, _)| name.contains(n)) {
        return Some((n.into(), "按名称识别".into()));
    }
    if let Some((n, _, _)) = CATEGORIES.iter().copied().find(|(_, c, _)| code.starts_with(c)) {
        return Some((n.into(), "按编码辅助识别".into()));
    }
    None
}

/// 票据科目：名称优先——属于八类往来或坏账准备的都不是票据；
/// 其余按一级编码前缀（1121、112101 银行承兑等子码）或名称含“应收票据”识别。
pub fn is_bill(code: &str, name: &str) -> bool {
    if EXCLUDED.iter().any(|t| name.contains(t)) {
        return false;
    }
    if CATEGORIES.iter().any(|(n, c, _)| name.contains(n) || code.starts_with(c)) {
        return false;
    }
    let level: String = code.trim().chars().take(4).collect();
    level == BILL_CODE || name.contains("应收票据")
}

/// 暂估往来识别：名称含“暂估”并可对应往来类别。
pub fn temporary_name(name: &str, code: &str) -> String {
    if !name.contains("暂估") {
        return String::new();
    }
    static TEMP: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"暂估(?:其他)?(?:应[收付](?:账款|款)?|预[收付](?:账款|款)?|合同资产|合同负债)").unwrap()
    });
    if let Some(hit) = TEMP.find(name) {
        return hit.as_str().to_owned();
    }
    if let Some((n, _, _)) = CATEGORIES.iter().copied().find(|(n, _, _)| name.contains(n)) {
        return format!("暂估{n}");
    }
    match CATEGORIES.iter().copied().find(|(_, c, _)| code.starts_with(c)) {
        Some((n, _, _)) => format!("暂估{n}"),
        None => String::new(),
    }
}

/// 期初输入行（已归并身份后）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpeningRow {
    pub original_code: String,
    pub original_name: String,
    pub code: String,   // 归集后科目编码（八类或 1121）
    pub category: String, // 归集类别名
    pub unit: String,   // 分户单位（已套有效归并）
    pub debit: i64,     // 借方余额
    pub credit: i64,    // 贷方余额
    pub buckets: Vec<i64>, // 期初指定档金额（借方正数；空=默认）
    pub temporary: bool,
    pub bill: String,   // 票据号（票据分户）
    pub year: i64,      // 原始年度
}

/// 序时账输入行。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JournalRow {
    pub original_code: String,
    pub original_name: String,
    pub bill_type: String,
    pub code: String,
    pub category: String,
    pub unit: String,
    pub date: String,
    pub debit: i64,
    pub credit: i64,
    pub memo: String,
    pub voucher: String, // 凭证唯一键 v
    pub word: String,
    pub no: String,
    pub src: i64,
    pub line: i64,
    pub id: i64, // entries.id
    pub temporary: bool,
    pub bill: String,
    pub year: i64,
}

/// 科目范围声明：非标一级科目经确认纳入某类别。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopeItem {
    pub level: String,     // 一级编码
    pub category: String,  // 八类之一
}

pub fn validate_scope(items: &[ScopeItem]) -> Result<()> {
    for it in items {
        let level = it.level.trim();
        ensure!(!level.is_empty(), "科目范围声明缺少一级编码");
        ensure!(
            CATEGORIES.iter().any(|(n, _, _)| *n == it.category),
            "科目范围声明的类别必须是八类之一：{} → {}",
            level,
            it.category
        );
        ensure!(
            !CATEGORIES.iter().any(|(_, c, _)| level.starts_with(c)),
            "{level} 属于八类标准科目，无需声明纳入，也不允许改类"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn 识别名称优先编码辅助() {
        // 暂估分支：归集前先由 temporary_name 识别，归属待用户确认。
        assert_eq!(temporary_name("应收账款—暂估", "2205"), "暂估应收账款");
        assert_eq!(classify("1122", "应收账款").unwrap().0, "应收账款");
        assert_eq!(classify("2203", "").unwrap().0, "预收账款");
        assert_eq!(classify("", "其他应付款").unwrap().1, "按名称识别");
        assert_eq!(classify("9999", "银行存款"), None);
        assert_eq!(classify("", "坏账准备"), None);
    }
    #[test]
    fn 票据与暂估() {
        assert!(is_bill("1121", "应收票据"));
        assert!(is_bill("", "应收票据"));
        assert!(is_bill("112101", "银行承兑汇票")); // 子码按一级前缀识别
        assert!(is_bill("112101.0", ""));
        // 名称优先：八类往来与坏账准备不按编码判票据。
        assert!(!is_bill("1122", "应收账款"));
        assert!(!is_bill("1121", "应收账款"));
        assert!(!is_bill("1121", "坏账准备"));
        assert!(!is_bill("220101", "应付票据"));
        assert_eq!(temporary_name("暂估应收账款", ""), "暂估应收账款");
        assert_eq!(temporary_name("应收账款", "1122"), "");
    }
    #[test]
    fn 编码归一() {
        assert_eq!(code_text("1122.0"), "1122");
        assert_eq!(code_text(" 1122 "), "1122");
    }
    #[test]
    fn 科目范围校验() {
        assert!(validate_scope(&[ScopeItem { level: "1401".into(), category: "其他应收款".into() }]).is_ok());
        assert!(validate_scope(&[ScopeItem { level: "1122".into(), category: "应付账款".into() }]).is_err());
        assert!(validate_scope(&[ScopeItem { level: "1401".into(), category: "存货".into() }]).is_err());
    }
}
