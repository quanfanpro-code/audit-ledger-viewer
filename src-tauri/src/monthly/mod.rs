use crate::db::{
    balance,
    query::{money, Query},
};
use anyhow::{ensure, Context, Result};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Default)]
struct Movement {
    value: Option<i128>,
    removed: String,
    pending: String,
    count: String,
}

fn decimal(n: i128) -> String {
    let x = n.abs();
    let s = format!(
        "{}{}.{:04}",
        if n < 0 { "-" } else { "" },
        x / 10000,
        x % 10000
    );
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn rate(now: Option<i128>, prior: Option<i128>) -> String {
    match (now, prior) {
        (Some(_), Some(0)) => "上期为零".into(),
        (Some(n), Some(p)) => {
            let delta = n - p;
            let bp = (delta.abs() * 10000 + p.abs() / 2) / p.abs();
            format!(
                "{}{}.{:02}%",
                if delta < 0 && bp > 0 { "-" } else { "" },
                bp / 100,
                bp % 100
            )
        }
        _ => "无法计算".into(),
    }
}

#[test]
fn 验收修复_趋势负变动舍入为零时不显示负号() {
    assert_eq!(rate(Some(99_999_999), Some(100_000_000)), "0.00%");
    assert_eq!(rate(Some(99_995_000), Some(100_000_000)), "-0.01%");
}

fn movement(report: &Value, code: &str) -> Result<Movement> {
    let matches = |s: &str| s == code || balance::is_child_code(code, s);
    let missing = report["missingIncome"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|key| {
            key.as_str()
                .and_then(|k| k.strip_prefix("科目:"))
                .is_some_and(matches)
        });
    let unreliable = report["coverage"]["ok"] != true
        || missing
        || report["reliability"]
            .as_object()
            .into_iter()
            .flatten()
            .any(|(k, state)| {
                matches(k)
                    && (state["movement"] == "缺依据" || state["closingTransfer"] == "缺依据")
            });
    let vouchers: BTreeSet<_> = report["pendingVouchers"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, _)| matches(k))
        .flat_map(|(_, ids)| {
            ids.as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
        })
        .collect();
    let (mut value, mut removed, mut pending) = (0i128, 0i128, 0i128);
    let mut found = false;
    for t in report["trace"].as_array().into_iter().flatten() {
        let k = t[1].as_str().context("报表取数缺少科目")?;
        if !matches(k) {
            continue;
        }
        found = true;
        let rule = &report["accounts"][k];
        let side = rule["side"].as_i64().context("科目缺少借贷方向")?;
        let show = rule["show"].as_i64().context("科目缺少列示方向")?;
        let amount =
            |i: usize| crate::reports::val(t[i].as_str().unwrap_or_default()).map(i128::from);
        let excluded = amount(5)?;
        value += (amount(4)? - excluded) * i128::from(side * show);
        removed += excluded;
        pending += amount(6)?;
    }
    Ok(Movement {
        value: (found && !unreliable).then_some(value),
        removed: if found {
            decimal(removed)
        } else {
            String::new()
        },
        pending: if found {
            decimal(pending)
        } else {
            String::new()
        },
        count: if found || !vouchers.is_empty() {
            vouchers.len().to_string()
        } else {
            String::new()
        },
    })
}

pub fn run(c: &mut Connection, a: &Value) -> Result<Value> {
    let mut result = read(c, a)?;
    if a["trend"] != true {
        return Ok(result);
    }
    let codes = requested_codes(a);
    let mut trends = result["trends"].take();
    let basis = result["basis"].as_str().context("缺少趋势依据")?;
    let periods: Vec<i64> = serde_json::from_value(result["periods"].clone())?;
    let (start, end) = balance::bounds(c, &Query::default())?;
    let raw: BTreeMap<_, _> = result["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| Some(((r[0].as_i64()?, r[1].as_str()?), r)))
        .collect();
    let mut amounts = BTreeMap::new();
    let mut failed = false;
    for p in periods {
        let prior = if p % 100 == 1 { p - 89 } else { p - 1 };
        let month = &mut trends[p.to_string()];
        for &code in &codes {
            if !month[code].is_null() {
                continue;
            }
            // 一期只取一次报表，跨期比较只保留所选科目的整数金额。
            for n in [p, p - 100, prior] {
                if let std::collections::btree_map::Entry::Vacant(entry) = amounts.entry(n) {
                    let mut values = BTreeMap::new();
                    if (start..=end).contains(&n) {
                        let report = crate::reports::run(
                            c,
                            &json!({
                                "from":n, "to":n, "readOnly":true, "monthlyJournal":true, "reclass":a["reclass"]
                            }),
                        )?;
                        for &k in &codes {
                            values.insert(k, movement(&report, k)?);
                        }
                    }
                    entry.insert(values);
                }
            }
            let empty = Movement::default();
            let now = amounts[&p].get(code).unwrap_or(&empty);
            let compare = |n| rate(now.value, amounts[&n].get(code).and_then(|x| x.value));
            let raw = raw.get(&(p, code)).copied().unwrap_or(&Value::Null);
            let values = json!([
                now.value.map(decimal).unwrap_or_default(),
                compare(p - 100),
                compare(prior),
                now.removed,
                now.pending,
                raw[6].as_str().unwrap_or_default(),
                raw[7].as_str().unwrap_or_default(),
                now.count
            ]);
            let key = json!([p, code, a["reclass"], "逐笔发生"]).to_string();
            if crate::db::saved::write(c, "趋势", &key, basis, p, &values).is_err() {
                failed = true;
            }
            month[code] = values;
        }
    }
    result["trends"] = trends;
    if failed {
        result["saveNotice"] = json!(crate::db::saved::NOTICE);
    }
    Ok(result)
}

fn requested_codes(a: &Value) -> Vec<&str> {
    a["code"]
        .as_str()
        .unwrap_or("")
        .split([',', '，', ' '])
        .filter(|v| !v.is_empty())
        .collect()
}

pub fn read(c: &Connection, a: &Value) -> Result<Value> {
    let from = a["from"].as_i64().unwrap_or(0);
    let to = a["to"].as_i64().unwrap_or(0);
    ensure!(
        from >= 190001
            && to <= 999912
            && to >= from
            && to - from < 10000
            && (1..=12).contains(&(from % 100))
            && (1..=12).contains(&(to % 100)),
        "请核对起止月份"
    );
    let tx = c.unchecked_transaction().ok();
    let mut rows = vec![];
    let mut trends = json!({});
    let trend_basis = if a["trend"] == true {
        crate::db::saved::basis(c, true, true)?
    } else {
        String::new()
    };
    let mut by = std::collections::BTreeMap::<String, Vec<Value>>::new();
    let codes = requested_codes(a);
    let aux = a["aux"].as_str().unwrap_or("");
    let same = a["mode"] == "same_month";
    let matrix = same || a["mode"] == "continuous" || a["trend"] == true;
    let month = a["month"].as_i64().unwrap_or(to % 100);
    ensure!(!same || (1..=12).contains(&month), "月份无效");
    let mut periods = vec![];
    let kind = if aux.is_empty() {
        "月度"
    } else {
        "辅助月度"
    };
    let basis = crate::db::saved::basis(c, false, !aux.is_empty())?;
    let mut built = 0;
    let mut notice = "";
    let mut p = if same {
        from / 100 * 100 + month + if from % 100 > month { 100 } else { 0 }
    } else {
        from
    };
    while p <= to {
        periods.push(p);
        if a["trend"] == true {
            for code in &codes {
                let key = json!([p, code, a["reclass"], "逐笔发生"]).to_string();
                if let Some(x) =
                    crate::db::saved::read::<[String; 8]>(c, "趋势", &key, &trend_basis)
                {
                    trends[p.to_string()][*code] = json!(x);
                }
            }
        }
        let key = json!([p, aux, a["exactAux"], a["runningBalance"], "逐笔发生"]).to_string();
        let data = if let Some(rows) =
            crate::db::saved::read::<Vec<(bool, Value)>>(c, kind, &key, &basis)
        {
            rows
        } else {
            built += 1;
            let rows = month_rows(c, p, aux, a)?;
            if crate::db::saved::write(c, kind, &key, &basis, p, &rows).is_err() {
                notice = crate::db::saved::NOTICE
            }
            rows
        };
        for (root, row) in data {
            if codes.is_empty() && aux.is_empty() && !root
                || !codes.is_empty()
                    && !codes.iter().any(|v| {
                        row[1] == *v || row[2].as_str().is_some_and(|name| name.ends_with(v))
                    })
            {
                continue;
            }
            if matrix {
                let group = by.entry(json!([row[1], row[12]]).to_string()).or_default();
                group.resize(periods.len(), Value::Null);
                group[periods.len() - 1] = row.clone();
            }
            rows.push(row);
        }
        p += if same {
            100
        } else if p % 100 == 12 {
            89
        } else {
            1
        };
    }
    if tx.is_some_and(|t| t.commit().is_err()) {
        notice = crate::db::saved::NOTICE
    }
    if matrix {
        for group in by.values_mut() {
            group.resize(periods.len(), Value::Null);
        }
        return Ok(
            json!({"periods":periods,"rows":rows,"trends":trends,"basis":trend_basis,"built":built,"saveNotice":notice,"matrix":by.into_values().collect::<Vec<_>>()}),
        );
    }
    Ok(json!(rows))
}

fn month_rows(c: &Connection, p: i64, aux: &str, a: &Value) -> Result<Vec<(bool, Value)>> {
    let mut result = Vec::new();
    let q = Query {
        from: p,
        to: p,
        page: "月间".into(),
        running_balance: a["runningBalance"].as_bool(),
        aux: aux.into(),
        exact_aux: a["exactAux"] == true,
        level: usize::MAX,
        full: true,
        ..Default::default()
    };
    let t = balance::build(c, &q, !aux.is_empty())?;
    let adjusted = p % 100 == 12
        && c.query_row(
            "SELECT EXISTS(SELECT 1 FROM flows WHERE p BETWEEN ? AND ?)",
            [p + 1, p + 87],
            |r| r.get::<_, bool>(0),
        )?;
    for mut r in t.rows {
        if adjusted && !r[13].contains("含调整期") {
            r[13].push_str(" · 含调整期数据")
        }
        let net = if r[6].is_empty() || r[7].is_empty() {
            String::new()
        } else {
            money(
                crate::reports::val(&r[6])?
                    .checked_sub(crate::reports::val(&r[7])?)
                    .context("月间净发生额超限")?,
            )
        };
        let row = json!([
            p,
            r[0],
            r[1],
            crate::importer::dims::decode(&r[3]),
            r[4],
            r[5],
            r[6],
            r[7],
            net,
            r[8],
            r[9],
            r[13],
            r[3],
            t.aux_members
                .get(&(r[0].clone(), r[3].clone()))
                .map(|keys| keys.iter().map(|(_, k)| k).collect::<Vec<_>>())
        ]);

        result.push((r[2] == "1", row));
    }
    Ok(result)
}

pub fn save_trends(c: &Connection, a: &Value) -> Result<Value> {
    let basis = crate::db::saved::basis(c, true, true)?;
    ensure!(a["basis"] == basis, "分析依据已更新，请重新查看");
    let rows: Vec<(i64, String, [String; 8])> = serde_json::from_value(a["rows"].clone())?;
    let tx = c.unchecked_transaction()?;
    for (p, code, values) in rows {
        let key = json!([p, code, a["reclass"], "逐笔发生"]).to_string();
        crate::db::saved::write(&tx, "趋势", &key, &basis, p, &values)?;
    }
    tx.commit()?;
    Ok(Value::Null)
}
