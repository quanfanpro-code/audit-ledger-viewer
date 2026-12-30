use super::*;
#[test]
fn 原账170_中间无分录不否定整个区间() {
    let p = Period::new(202601, 202603, &[202601, 202603].into(), true).unwrap();
    assert!(p.ok);
    assert_eq!(p.factor, 4.);
    assert!(!Period::new(202601, 202603, &Set::new(), true).unwrap().ok);
}
pub fn serial(p: i64) -> i64 {
    p / 100 * 12 + p % 100 - 1
}
pub fn month(i: i64) -> i64 {
    i / 12 * 100 + i % 12 + 1
}
#[derive(Clone, Debug, Serialize, serde::Deserialize)]
pub struct Period {
    pub from: i64,
    pub to: i64,
    pub label: String,
    pub factor: f64,
    pub ok: bool,
    pub prior: Option<usize>,
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub point_prior: Option<usize>,
}
impl Period {
    pub fn new(from: i64, to: i64, months: &Set<i64>, annual: bool) -> Result<Self> {
        Self::with_basis(from, to, months, annual, false, months)
    }
    fn with_basis(
        from: i64,
        to: i64,
        months: &Set<i64>,
        annual: bool,
        cumulative: bool,
        journal: &Set<i64>,
    ) -> Result<Self> {
        ensure!(
            from >= 190001
                && to <= 999912
                && to >= from
                && to - from < 10000
                && (1..=12).contains(&(from % 100))
                && (1..=12).contains(&(to % 100)),
            "请核对期间"
        );
        let n = serial(to) - serial(from) + 1;
        let gaps = (serial(from)..=serial(to))
            .map(month)
            .filter(|p| !months.contains(p))
            .map(|p| p.to_string())
            .collect::<Vec<_>>();
        // 原表累计只证明自身区间。逐笔分析按起止月份界定范围，中间没有分录不等于漏导。
        let ok = cumulative || gaps.is_empty() || journal.contains(&from) && journal.contains(&to);
        let (year, first, last) = (from / 100, from % 100, to % 100);
        let mut label = if year != to / 100 {
            format!("{year}年{first}月–{}年{last}月", to / 100)
        } else if first == 1 && last == 12 {
            format!("{year}年")
        } else if first == last {
            format!("{year}年{first}月")
        } else {
            format!("{year}年{first}—{last}月")
        };
        let mut factor = 1.;
        if !ok {
            label += &format!(
                " 主账有发生依据{}/{}月，{}未见分月依据，不可年化",
                n - gaps.len() as i64,
                n,
                gaps.join("、")
            )
        } else if n > 12 {
            label += " 超过12个月，不年化"
        } else if annual && n < 12 {
            label += " 已年化";
            factor = 12. / n as f64
        }
        if cumulative && !gaps.is_empty() {
            label.push_str(" 按原表累计");
        } else if ok && !gaps.is_empty() {
            label.push_str(" 按已导入分录");
        }
        if months
            .range(from..=if to % 100 == 12 { to + 87 } else { to })
            .any(|m| m % 100 > 12)
        {
            label += " 含调整期数据"
        }
        Ok(Self {
            from,
            to,
            label,
            factor,
            ok,
            prior: None,
            point_prior: None,
        })
    }
}
#[derive(Default)]
pub(super) struct Coverage {
    pub flows: Set<i64>,
    pub journal: Set<i64>,
    pub ranges: Set<(i64, i64)>,
}
impl Coverage {
    pub fn period(&self, from: i64, to: i64, annual: bool) -> Result<Period> {
        Period::with_basis(
            from,
            to,
            &self.flows,
            annual,
            self.ranges.contains(&(from, to)),
            &self.journal,
        )
    }
}
pub fn periods_with_ranges(
    a: &Value,
    months: &Set<i64>,
    coverage: &Coverage,
) -> Result<Vec<Period>> {
    let mode = strv(&a["mode"]);
    let parallel = mode == "分月分季度" && a["same"] == true;
    let (f, t) = if matches!(mode, "自定义期间" | "多年度比较") {
        (0, 0)
    } else {
        let t = a["to"].as_i64().context("选择截止月")?;
        let f = if parallel {
            t
        } else {
            a["from"].as_i64().context("选择起始月")?
        };
        Period::new(f, t, months, false)?;
        (f, t)
    };
    let cross = matches!(mode, "" | "同比分析") && f / 100 != t / 100;
    let trend = cross && (f % 100, t % 100) != (1, 12) && f % 100 != t % 100;
    let years = months
        .iter()
        .map(|p| p / 100)
        .filter(|&y| {
            if cross {
                (f / 100..=t / 100).contains(&y)
            } else {
                y >= a["first"].as_i64().unwrap_or(0) && y <= a["last"].as_i64().unwrap_or(9999)
            }
        })
        .collect::<Set<_>>();
    let step = if !trend && a["quarter"] == true { 3 } else { 1 };
    let mut bounds = vec![];
    let continuous = trend || mode == "环比分析" || mode == "分月分季度" && !parallel;
    if mode == "自定义期间" {
        bounds = serde_json::from_value(a["ranges"].clone())?
    } else if continuous {
        let mut m = serial(f);
        while m <= serial(t) {
            let end = (m + step - 1 - m % step).min(serial(t));
            bounds.push((month(m), month(end)));
            m = end + 1;
        }
    } else {
        for y in years {
            let (start, end) = match mode {
                "多年度比较" => {
                    let mut it = months
                        .range(y * 100 + 1..y * 100 + 100)
                        .map(|p| (*p).min(y * 100 + 12));
                    let first = it.next().unwrap();
                    (first, it.last().unwrap_or(first))
                }
                "分月分季度" => {
                    let m = (t % 100 - 1) / step * step + 1;
                    (y * 100 + m, y * 100 + m + step - 1)
                }
                _ => (y * 100 + f % 100, y * 100 + t % 100),
            };
            bounds.push((start, end))
        }
    }
    ensure!(!bounds.is_empty(), "期间内没有数据");
    let annual = a["annual"] == true
        && (a["batch"] == true || matches!(a["kind"].as_u64(), Some(3 | 5 | 9)));
    let mut out: Vec<Period> = vec![];
    for (f, t) in bounds {
        let mut p = coverage.period(f, t, annual)?;
        p.prior = if mode == "自定义期间" {
            out.len().checked_sub(1)
        } else if continuous {
            out.iter().rposition(|q| {
                serial(q.to) + 1 == serial(f)
                    && serial(q.to) - serial(q.from) == serial(t) - serial(f)
            })
        } else {
            out.iter()
                .position(|q| q.from == f - 100 && q.to == t - 100)
        };
        p.point_prior = if mode == "自定义期间" || continuous {
            out.len().checked_sub(1)
        } else {
            out.iter().position(|q| q.to == t - 100)
        };
        if let Some(i) = p.prior {
            if !out[i].ok || !p.ok {
                p.prior = None
            }
        }
        if p.prior.is_none() && p.point_prior.is_none() && !out.is_empty() {
            p.label += " 比较期缺失或不可比"
        }
        out.push(p)
    }
    Ok(out)
}
