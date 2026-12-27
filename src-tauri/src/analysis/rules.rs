use super::*;
fn combine(v: &Value, items: impl Iterator<Item = bool>) -> bool {
    let mut items = items.peekable();
    items.peek().is_some()
        && if v == "或" {
            items.any(|b| b)
        } else {
            items.all(|b| b)
        }
}
pub fn alerts(a: &Value, x: Option<f64>, y: Option<f64>, z: Option<f64>) -> String {
    if a["alerts"] != true {
        return String::new();
    }
    let Some(x) = x else { return String::new() };
    let delta = y.map(|v| x - v);
    let mut hits = vec![];
    for (i, r) in arr(&a["rules"]).iter().enumerate() {
        if r["on"] != true {
            continue;
        }
        let mut reasons = vec![];
        let yes = combine(
            &r["join"],
            arr(&r["groups"]).iter().map(|g| {
                let mut group = vec![];
                let pass = combine(
                    &g["join"],
                    arr(&g["items"]).iter().map(|item| {
                        let key = strv(&item["key"]);
                        let dir = strv(&item["dir"]);
                        let op = strv(&item["op"]);
                        let limit = item["value"].as_f64().unwrap_or(0.);
                        if dir == "上升" && !delta.is_some_and(|v| v > 0.)
                            || dir == "下降" && !delta.is_some_and(|v| v < 0.)
                        {
                            return false;
                        }
                        let yes = match key {
                            "新增" => y == Some(0.) && x != 0.,
                            "归零" => x == 0. && y.is_some_and(|v| v != 0.),
                            "趋势反转" => y.zip(z).is_some_and(|(y, z)| (x - y) * (y - z) < 0.),
                            _ => match key {
                                "变动额" => delta,
                                "变动率" => {
                                    y.filter(|v| *v != 0.).map(|v| 100. * (x - v) / v.abs())
                                }
                                "本期金额" => Some(x),
                                "上期金额" => y,
                                _ => None,
                            }
                            .is_some_and(|v| {
                                let v = if dir == "绝对值"
                                    || matches!(dir, "上升" | "下降")
                                        && matches!(key, "变动额" | "变动率")
                                {
                                    v.abs()
                                } else {
                                    v
                                };
                                match op {
                                    "≥" => v >= limit,
                                    "≤" => v <= limit,
                                    "=" => v == limit,
                                    "<" => v < limit,
                                    _ => v > limit,
                                }
                            }),
                        };
                        if yes {
                            group.push(if matches!(key, "新增" | "归零" | "趋势反转") {
                                key.into()
                            } else {
                                format!(
                                    "{key}{dir}{op}{limit}{}",
                                    if key == "变动率" { "%" } else { "" }
                                )
                            })
                        }
                        yes
                    }),
                );
                if pass {
                    reasons.push(group.join("、"))
                }
                pass
            }),
        );
        if yes {
            hits.push(format!("规则{} {}", i + 1, reasons.join("；")))
        }
    }
    hits.join(" / ")
}
