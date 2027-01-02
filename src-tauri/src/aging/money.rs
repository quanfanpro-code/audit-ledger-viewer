// 账龄金额：全模块统一用“万分之一元”整数（i64），与账套 entries 的 dr/cr 同精度。
// 解析算术与 importer::parse::amount 保持同一 checked 规则（超限即报错，不回绕、不 panic）；
// 差别仅两点：本入口空串报错、不接受括号负数，且按符号有界转换以表达 i64::MIN
// （importer::parse::amount 先转正数幅度再取负，恰好无法表达 i64::MIN，已反馈导入分工）。
// 汇总时先用 i128 累加并做溢出检查；展示层用精确十进制字符串。

use anyhow::{ensure, Context, Result};

/// 元 → 万分之一元 整数（只接受最多 4 位小数，超出按导入同款“五入且偶数”规则进位）。
pub fn parse(text: &str) -> Result<i64> {
    let v = text.trim();
    ensure!(!v.is_empty(), "金额为空");
    ensure!(
        !(v.starts_with('(') || v.starts_with('（')),
        "账龄金额不接受括号负数口径 {v}"
    );
    let raw = v.replace([',', '，', '￥', ' '], "").replace('−', "-");
    let (neg, num) = match raw.strip_prefix('-') {
        Some(n) => (true, n),
        None => (false, raw.strip_prefix('+').unwrap_or(&raw)),
    };
    let (whole, frac) = num.split_once('.').unwrap_or((num, ""));
    ensure!(
        (!whole.is_empty() || !frac.is_empty())
            && whole.bytes().chain(frac.bytes()).all(|c| c.is_ascii_digit()),
        "无法识别金额 {v}"
    );
    let mut n: i128 = if whole.is_empty() {
        0
    } else {
        whole
            .parse::<i128>()
            .ok()
            .context("金额超限")?
            .checked_mul(10000)
            .context("金额超限")?
    };
    let padded = format!("{frac}00000");
    n = n
        .checked_add(padded[..4].parse::<i128>().ok().context("金额格式有误")?)
        .context("金额超限")?;
    // 第 5 位起四舍五入：>5 或 =5 且奇数/后续有非零时进位，与账套导入保持一致。
    if padded.as_bytes()[4] > b'5'
        || padded.as_bytes()[4] == b'5' && (n % 2 != 0 || padded[5..].bytes().any(|b| b != b'0'))
    {
        n = n.checked_add(1).context("金额超限")?;
    }
    // 符号感知的有界转换：i64::MIN 的绝对值比 i64::MAX 大 1，也必须能表达。
    let bound = if neg { i64::MAX as i128 + 1 } else { i64::MAX as i128 };
    ensure!(n <= bound, "金额超限 {v}");
    Ok(if neg {
        if n == i64::MAX as i128 + 1 {
            i64::MIN
        } else {
            -(n as i64)
        }
    } else {
        n as i64
    })
}

/// 万分之一元 → 精确十进制字符串（保留 4 位小数；对外显示精度由界面裁剪）。
pub fn fmt(n: i64) -> String {
    let neg = n < 0;
    let a = n.unsigned_abs();
    format!("{}{}.{:04}", if neg { "-" } else { "" }, a / 10000, a % 10000)
}

/// i128 求和收敛回 i64，超限即报错，不允许静默截断。
pub fn seal(v: i128) -> Result<i64> {
    i64::try_from(v).context("账龄金额合计超出上限")
}

/// i64 加法收敛，超限报错（批次占用、额度递减等就地累加共用）。
#[cfg(test)]
pub fn bump(v: i64, d: i64) -> Result<i64> {
    v.checked_add(d).context("账龄金额合计超出上限")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn 四位小数精度() {
        assert_eq!(parse("12.3456").unwrap(), 123456);
        assert_eq!(parse("12.3456").unwrap() - parse("0.0001").unwrap(), 123455);
        assert_eq!(fmt(123455), "12.3455");
        assert_eq!(fmt(-100000000), "-10000.0000");
        assert_eq!(parse("1,234.56").unwrap(), 12345600);
        assert_eq!(parse("(3.5)").map_err(|_| ()), Err(())); // 括号负数不在此入口支持
        assert_eq!(parse("-0.00005").unwrap(), 0); // 五入偶数：0.00005 → 0
        assert_eq!(parse("0.00015").unwrap(), 2);
    }
    #[test]
    fn 超限整数位报错不回绕() {
        // 38 位整数 ×10000 超出 i128，checked_mul 报错而非回绕。
        let huge = "9".repeat(38);
        assert!(parse(&huge).is_err(), "超出 i128×10000 必须报错");
        // 16 位整数 ×10000 仍可用 i128 表达，但已超 i64 → 必须报错。
        let over64 = format!("{}.5", "9".repeat(16));
        assert!(parse(&over64).is_err(), "超出 i64 必须报错");
    }
    #[test]
    fn i64边界值() {
        // i64::MIN = -922337203685477.5808（万分之一元）恰好可表达。
        assert_eq!(parse("-922337203685477.5808").unwrap(), i64::MIN);
        // 超过一位即超限。
        assert!(parse("-922337203685477.5809").is_err());
        assert_eq!(parse("922337203685477.5807").unwrap(), i64::MAX);
        // 四舍五入越界同样报错。
        assert!(parse("922337203685477.58075").is_err());
    }
    #[test]
    fn 空串与非法输入() {
        assert!(parse("").is_err());
        assert!(parse("  ").is_err());
        assert!(parse("abc").is_err());
        assert_eq!(parse("12.34567").unwrap(), 123457); // 第 5 位进位
    }
}
