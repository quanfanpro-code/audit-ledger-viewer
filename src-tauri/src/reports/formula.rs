use anyhow::{ensure, Context, Result};
use std::collections::BTreeMap;
type Values = BTreeMap<String, i64>;
type Formulas = BTreeMap<String, String>;
pub fn checked(forms: &Formulas, base: &Values) -> Result<(Values, Vec<String>)> {
    fn visit(
        k: &str,
        forms: &Formulas,
        path: &mut Vec<String>,
        seen: &mut std::collections::BTreeSet<String>,
    ) -> Result<()> {
        if seen.contains(k) {
            return Ok(());
        }
        let Some(text) = forms.get(k) else {
            return Ok(());
        };
        ensure!(
            !path.iter().any(|x| x == k),
            "循环引用 {} → {k}",
            path.join(" → ")
        );
        ensure!(text.len() <= 2048 && path.len() < 100, "公式过长");
        path.push(k.into());
        for (_, name) in tokens(text)? {
            if let Some(n) = name {
                visit(n, forms, path, seen)?
            }
        }
        path.pop();
        seen.insert(k.into());
        Ok(())
    }
    let mut seen = Default::default();
    for k in forms.keys() {
        visit(k, forms, &mut vec![], &mut seen)?;
    }
    let mut done = Values::new();
    let mut warnings = vec![];
    for k in forms.keys() {
        if let Err(e) = resolve(k, forms, base, &mut done, &mut vec![]) {
            let reason = e.to_string();
            if reason.starts_with("缺少项目") || reason == "公式除零" {
                warnings.push(format!("{k} 留空，{reason}"))
            } else {
                return Err(e);
            }
        }
    }
    for (k, text) in forms {
        if done.contains_key(k)
            && !excel_safe(text, |name| {
                done.get(name).or_else(|| base.get(name)).copied()
            })
        {
            warnings.push(format!(
                "{k} 超出 Excel 精确计算范围，导出保留程序值，不联动重算"
            ));
        }
    }
    Ok((done, warnings))
}
fn tokens(mut s: &str) -> Result<Vec<(&str, Option<&str>)>> {
    let mut v = vec![];
    while !s.trim_start().is_empty() {
        s = s.trim_start();
        if s.starts_with(['+', '-', '*', '/', '(', ')']) {
            v.push((&s[..1], None));
            s = &s[1..];
            continue;
        }
        if let Some(t) = s.strip_prefix('[') {
            let (name, tail) = t.split_once(']').context("缺少 ]")?;
            v.push(("", Some(name)));
            s = tail;
            continue;
        }
        let i = s.find(['+', '-', '*', '/', '(', ')']).unwrap_or(s.len());
        let n = s[..i].trim();
        s = &s[i..];
        if n.bytes().all(|x| x.is_ascii_digit() || x == b'.') {
            crate::importer::parse::amount(n)?;
            v.push((n, None))
        } else {
            v.push(("", Some(n)))
        }
    }
    Ok(v)
}
#[cfg(test)]
pub fn evaluate(forms: &Formulas, base: &Values) -> Result<Values> {
    let mut done = Values::new();
    for key in forms.keys() {
        resolve(key, forms, base, &mut done, &mut vec![])?;
    }
    Ok(done)
}
fn resolve(
    key: &str,
    forms: &Formulas,
    base: &Values,
    done: &mut Values,
    path: &mut Vec<String>,
) -> Result<i64> {
    if let Some(&v) = done.get(key) {
        return Ok(v);
    }
    let Some(text) = forms.get(key) else {
        return base
            .get(key)
            .copied()
            .with_context(|| format!("缺少项目 {key}"));
    };
    ensure!(
        !path.iter().any(|s| s == key),
        "循环引用 {} → {key}",
        path.join(" → ")
    );
    ensure!(path.len() < 100 && text.len() <= 2048, "公式过长");
    path.push(key.into());
    let mut s = text.as_str();
    let n = expr(&mut s, 0, &mut true, &mut |k| {
        resolve(k, forms, base, done, path)
    })?;
    ensure!(s.trim().is_empty(), "公式余项 {s}");
    path.pop();
    done.insert(key.into(), n);
    Ok(n)
}
// 与程序计算共用解析和截位顺序，连取商前的乘积也要在连续精确整数范围内。
pub(crate) fn excel_safe(mut text: &str, mut value: impl FnMut(&str) -> Option<i64>) -> bool {
    let mut safe = true;
    expr(&mut text, 0, &mut safe, &mut |key| {
        value(key).context("缺少取数项")
    })
    .is_ok()
        && text.trim().is_empty()
        && safe
}
fn exact(n: i128) -> bool {
    n.abs() <= 9_007_199_254_740_991
}
fn expr(
    s: &mut &str,
    min: u8,
    safe: &mut bool,
    get: &mut impl FnMut(&str) -> Result<i64>,
) -> Result<i64> {
    *s = s.trim_start();
    let mut n = if let Some(t) = s.strip_prefix('(') {
        *s = t;
        let a = expr(s, 0, safe, get)?;
        *s = s.trim_start().strip_prefix(')').context("缺少右括号")?;
        a
    } else if let Some(t) = s.strip_prefix('-') {
        *s = t;
        expr(s, 3, safe, get)?.checked_neg().context("金额超限")?
    } else if let Some(t) = s.strip_prefix('[') {
        let (k, tail) = t.split_once(']').context("缺少 ]")?;
        *s = tail;
        get(k)?
    } else {
        let i = s.find(['+', '-', '*', '/', ')', '(']).unwrap_or(s.len());
        let key = s[..i].trim();
        ensure!(!key.is_empty(), "缺少取数项");
        *s = &s[i..];
        if key.bytes().all(|x| x.is_ascii_digit() || x == b'.') {
            crate::importer::parse::amount(key)?.context("常数无效")?
        } else {
            get(key)?
        }
    };
    // Excel 解析公式字面量只保留十五位有效数字，低于 2^53 也可能截掉末位。
    *safe &= n.unsigned_abs() < 1_000_000_000_000_000 || n % 10 == 0;
    loop {
        *safe &= exact(i128::from(n));
        *s = s.trim_start();
        let op = s.chars().next().unwrap_or(' ');
        let p = match op {
            '+' | '-' => 1,
            '*' | '/' => 2,
            _ => break,
        };
        if p < min {
            break;
        }
        *s = &s[1..];
        let b = expr(s, p + 1, safe, get)? as i128;
        let a = n as i128;
        n = i64::try_from(match op {
            '+' => a + b,
            '-' => a - b,
            '*' => {
                *safe &= exact(a * b);
                a * b / 10000
            }
            _ => {
                ensure!(b != 0, "公式除零");
                *safe &= exact(a * 10000);
                a * 10000 / b
            }
        })
        .context("公式结果超限")?;
    }
    Ok(n)
}

// 全程按万分之一元计算，乘除只取整数商，避免先舍入把临界小数推过截断点。
pub(crate) fn export_expr(text: &str, mut address: impl FnMut(&str) -> String) -> Result<String> {
    fn part(
        tokens: &[(&str, Option<&str>)],
        i: &mut usize,
        min: u8,
        address: &mut impl FnMut(&str) -> String,
    ) -> Result<String> {
        let (sym, key) = *tokens.get(*i).context("缺少公式项")?;
        *i += 1;
        let mut s = if let Some(name) = key {
            format!("ROUND({}*10000,0)", address(name))
        } else if sym == "(" {
            let inner = part(tokens, i, 0, address)?;
            ensure!(tokens.get(*i).is_some_and(|v| v.0 == ")"), "括号不完整");
            *i += 1;
            format!("({inner})")
        } else if sym == "-" {
            format!("-{}", part(tokens, i, 3, address)?)
        } else {
            ensure!(
                sym.bytes().all(|v| v.is_ascii_digit() || v == b'.'),
                "常数无效"
            );
            crate::importer::parse::amount(sym)?
                .context("常数为空")?
                .to_string()
        };
        while let Some(&(op, _)) = tokens.get(*i) {
            let prec = match op {
                "+" | "-" => 1,
                "*" | "/" => 2,
                _ => break,
            };
            if prec < min {
                break;
            }
            *i += 1;
            let right = part(tokens, i, prec + 1, address)?;
            s = match op {
                "*" => format!("QUOTIENT({s}*{right},10000)"),
                "/" => format!("QUOTIENT({s}*10000,{right})"),
                _ => format!("{s}{op}{right}"),
            };
        }
        Ok(s)
    }
    ensure!(text.len() <= 2048, "公式过长");
    let parsed = tokens(text)?;
    let mut i = 0;
    let s = part(&parsed, &mut i, 0, &mut address)?;
    ensure!(i == parsed.len(), "公式未完整解析");
    Ok(format!("({s})/10000"))
}
