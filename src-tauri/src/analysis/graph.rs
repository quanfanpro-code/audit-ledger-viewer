use super::*;
pub type Id = usize;
pub fn calc(op: &str, v: &[f64]) -> Option<f64> {
    let x = *v.first()?;
    let y = v.get(1).copied().unwrap_or(0.);
    let n = match op {
        "sum" => v.iter().sum(),
        "avg" => v.iter().sum::<f64>() / v.len() as f64,
        "max" => v.iter().copied().reduce(f64::max)?,
        "min" => v.iter().copied().reduce(f64::min)?,
        "rank" => 1. + v[1..].iter().filter(|&&n| n > x).count() as f64,
        "sub" => x - y,
        "neg" => -x,
        "mul" => v.iter().product(),
        "pp" => (x - y) * 100.,
        "ratio" => x / y,
        "turn" => x / y * v[2],
        "rate" => (x - y) / y.abs(),
        "cagr" if x > 0. && y > 0. && v[2] > 0. => (x / y).powf(1. / v[2]) - 1.,
        _ => return None,
    };
    n.is_finite().then_some(n)
}
#[derive(Default, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize, Debug)]
pub enum State {
    有效数值,
    无业务,
    缺依据,
    无法计算,
    #[default]
    不适用,
}
#[derive(Default, Clone, Serialize, serde::Deserialize)]
pub struct Node {
    pub state: State,
    pub name: String,
    pub value: Option<f64>,
    pub raw: String,
    pub op: String,
    pub deps: Vec<Id>,
    pub reason: String,
    pub percent: bool,
    pub sources: Vec<Value>,
    pub unsafe_num: bool,
}
#[derive(Default, Serialize, serde::Deserialize)]
pub struct Graph(pub Vec<Node>);
impl Graph {
    pub fn push(&mut self, node: Node) -> Id {
        let id = self.0.len();
        self.0.push(node);
        id
    }
    pub fn blank(&mut self, name: &str, state: State, reason: &str) -> Id {
        self.push(Node {
            name: name.into(),
            state,
            reason: reason.into(),
            ..Default::default()
        })
    }
    // 报表和分析共用空值口径。无业务可略过，缺依据必须阻断合计。
    pub fn report_input(
        &mut self,
        r: &Value,
        k: &str,
        label: &str,
        x: &str,
        point: Option<i64>,
    ) -> Id {
        if x == "0.00" && arr(&r["inactiveItems"]).iter().any(|v| v == k) {
            let id = self.input(label, x);
            self.0[id].state = State::无业务;
            self.0[id].reason = "原表发生额和余额均为零".into();
            return id;
        }
        if !x.is_empty() {
            return self.input(label, x);
        }
        if let Some(p) = point {
            if arr(&r["missingBalance"][p.to_string()])
                .iter()
                .any(|v| v == k)
            {
                return self.blank(label, State::缺依据, "余额、映射或重分类依据不完整");
            }
            return self.blank(label, State::无业务, "本期无业务或余额");
        }
        if arr(&r["missingIncome"]).iter().any(|v| v == k) {
            self.blank(k, State::缺依据, "发生额或结转待核")
        } else if !r["settings"]["forms"][k].is_null() {
            if arr(&r["warnings"])
                .iter()
                .any(|v| strv(v) == format!("{k} 留空，公式除零"))
            {
                self.blank(k, State::无法计算, "公式除零")
            } else {
                self.blank(k, State::缺依据, "公式引用项目缺失")
            }
        } else {
            self.blank(k, State::无业务, "本期无发生额")
        }
    }
    pub fn input(&mut self, name: &str, x: &str) -> Id {
        let value = x.parse::<f64>().ok();
        self.push(Node {
            name: name.into(),
            state: if value.is_some() {
                State::有效数值
            } else {
                State::缺依据
            },
            raw: x.into(),
            value,
            unsafe_num: value.is_some() && crate::exporter::long(x),
            reason: if value.is_none() {
                "缺少取数依据".into()
            } else {
                String::new()
            },
            ..Default::default()
        })
    }
    pub fn op(&mut self, name: &str, op: &str, deps: &[Id]) -> Id {
        if op == "sum" && deps.len() > 100 {
            let partial = deps
                .chunks(100)
                .map(|part| self.op("分组合计", "sum", part))
                .collect::<Vec<_>>();
            return self.op(name, op, &partial);
        }
        if deps.is_empty() || op == "rank" && deps.len() < 2 {
            return self.blank(name, State::不适用, "没有适用的比较对象");
        }
        let nums = deps
            .iter()
            .map(|&i| self.0[i].value)
            .collect::<Option<Vec<_>>>();
        let value = nums.as_ref().and_then(|v| calc(op, v));
        let state = if value.is_some() {
            State::有效数值
        } else {
            [State::缺依据, State::不适用, State::无法计算, State::无业务]
                .into_iter()
                .find(|s| deps.iter().any(|&i| self.0[i].state == *s))
                .unwrap_or(State::无法计算)
        };
        let reason = if value.is_some()
            && matches!(op, "ratio" | "turn")
            && self.0[deps[1]].value.is_some_and(|n| n < 0.)
        {
            "分母为负，按实际符号计算"
        } else if value.is_some() {
            ""
        } else if op == "cagr" {
            "首末值非正、缺数或年数无效"
        } else if matches!(op, "rate" | "sub" | "pp")
            && deps.len() == 2
            && self.0[deps[1]].value.is_none()
        {
            "比较期缺失"
        } else if nums.is_none() {
            "缺少取数或不可比"
        } else if op == "rate" {
            "上期为零"
        } else {
            "分母为零"
        };
        self.push(Node {
            name: name.into(),
            value,
            op: op.into(),
            deps: deps.to_vec(),
            percent: matches!(op, "rate" | "cagr")
                || name.ends_with('率') && !name.ends_with("周转率")
                || op != "pp" && name.starts_with("占"),
            state,
            reason: if let Some(n) = deps
                .iter()
                .map(|&i| &self.0[i])
                .find(|n| n.value.is_none() && n.state == state)
            {
                format!("{}：{}", n.name, n.reason)
            } else {
                reason.into()
            },
            unsafe_num: deps.iter().any(|&i| self.0[i].unsafe_num),
            ..Default::default()
        })
    }
    pub fn explain(
        &self,
        i: Id,
        seen: &mut Set<Id>,
        forms: &mut Vec<String>,
        trace: &mut Vec<Value>,
    ) {
        if !seen.insert(i) {
            return;
        }
        let n = &self.0[i];
        trace.extend(n.sources.clone());
        let names = n
            .deps
            .iter()
            .map(|&d| self.0[d].name.clone())
            .collect::<Vec<_>>();
        if !n.op.is_empty() {
            forms.push(format!("{} = {}", n.name, expression(&n.op, &names)))
        }
        for &d in &n.deps {
            self.explain(d, seen, forms, trace)
        }
    }
}
pub fn expression(op: &str, a: &[String]) -> String {
    let x = a.first().map(String::as_str).unwrap_or("0");
    let y = a.get(1).map(String::as_str).unwrap_or("0");
    match op {
        "avg" | "sum" | "max" | "min" => format!(
            "{}({})",
            if op == "avg" {
                "AVERAGE".into()
            } else {
                op.to_uppercase()
            },
            a.join(",")
        ),
        "rank" => format!(
            "1+SUM({})",
            a[1..]
                .iter()
                .map(|v| format!("--({v}>{x})"))
                .collect::<Vec<_>>()
                .join(",")
        ),
        "neg" => format!("-{x}"),
        "sub" => format!("{x}-{y}"),
        "pp" => format!("({x}-{y})*100"),
        "mul" => a.join("*"),
        "ratio" => format!("{x}/{y}"),
        "turn" => format!("{x}/{y}*{}", a[2]),
        "rate" => format!("({x}-{y})/ABS({y})"),
        "cagr" => format!(r#"IF(MIN({x},{y},{0})>0,({x}/{y})^(1/{0})-1,"")"#, a[2]),
        _ => {
            let mut s = op.to_owned();
            for (i, v) in a.iter().enumerate() {
                s = s.replace(&format!("@{i}@"), v)
            }
            s
        }
    }
}
