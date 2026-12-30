use crate::db::{
    balance,
    query::{money, Query},
};
use anyhow::{ensure, Context, Result};
use rusqlite::Connection;
use serde_json::{json, Value};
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
    let mut rows = vec![];
    let mut by = std::collections::BTreeMap::<String, Vec<Value>>::new();
    let codes = a["code"]
        .as_str()
        .unwrap_or("")
        .split([',', '，', ' '])
        .filter(|v| !v.is_empty())
        .collect::<Vec<_>>();
    let aux = a["aux"].as_str().unwrap_or("");
    let same = a["mode"] == "same_month";
    let month = a["month"].as_i64().unwrap_or(to % 100);
    ensure!(!same || (1..=12).contains(&month), "月份无效");
    let mut periods = vec![];
    let mut p = if same {
        from / 100 * 100 + month + if from % 100 > month { 100 } else { 0 }
    } else {
        from
    };
    while p <= to {
        periods.push(p);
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
            if codes.is_empty() && aux.is_empty() && r[2] != "1"
                || !codes.is_empty() && !codes.iter().any(|&v| v == r[0] || r[1].ends_with(v))
            {
                continue;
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
            if same || a["mode"] == "continuous" {
                let group = by.entry(json!([r[0], r[3]]).to_string()).or_default();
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
    if same || a["mode"] == "continuous" {
        for group in by.values_mut() {
            group.resize(periods.len(), Value::Null);
        }
        return Ok(
            json!({"periods":periods,"rows":rows,"matrix":by.into_values().collect::<Vec<_>>()}),
        );
    }
    Ok(json!(rows))
}
