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
    let tx = c.unchecked_transaction().ok();
    let mut rows = vec![];
    let mut trends = json!({});
    let trend_basis = if a["trend"] == true {
        crate::db::saved::basis(c, true, true)?
    } else {
        String::new()
    };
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
                let key = json!([p, code, a["reclass"]]).to_string();
                if let Some(x) =
                    crate::db::saved::read::<[String; 8]>(c, "趋势", &key, &trend_basis)
                {
                    trends[p.to_string()][*code] = json!(x);
                }
            }
        }
        let key = json!([p, aux, a["exactAux"], a["runningBalance"]]).to_string();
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
            if same || a["mode"] == "continuous" {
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
    if same || a["mode"] == "continuous" {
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
        let key = json!([p, code, a["reclass"]]).to_string();
        crate::db::saved::write(&tx, "趋势", &key, &basis, p, &values)?;
    }
    tx.commit()?;
    Ok(Value::Null)
}
