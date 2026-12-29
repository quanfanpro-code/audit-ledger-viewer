use super::*;
// 未挂客户的同科目汇总行按各对象的差额归属，发现第二解即停。
pub(super) fn objects(r: &[Line], end: Instant) -> Option<Vec<Edge>> {
    let mut parts = BTreeMap::<&str, Vec<usize>>::new();
    for (i, x) in r.iter().enumerate() {
        parts.entry(&x.party).or_default().push(i)
    }
    let shared = parts.remove("")?;
    if parts.is_empty() || shared.iter().any(|&i| r[i].name != r[shared[0]].name) {
        return None;
    }
    let mut groups = parts.into_values().collect::<Vec<_>>();
    groups.sort();
    let mut needs = vec![];
    for (k, g) in groups.iter().enumerate() {
        let n = i64::try_from(-g.iter().map(|&i| r[i].net() as i128).sum::<i128>()).ok()?;
        if n != 0 {
            if g.len() < 2 {
                return None;
            }
            needs.push((k, n))
        }
    }
    if needs.len() < shared.len() || needs.len() > 512 {
        return None;
    }
    needs.sort_by_key(|&(_, n)| std::cmp::Reverse(n.abs()));
    let mut remaining = shared.iter().map(|&i| r[i].net()).collect::<Vec<_>>();
    fn solve(
        needs: &[(usize, i64)],
        remaining: &mut [i64],
        path: &mut Vec<usize>,
        found: &mut Vec<Vec<usize>>,
        budget: &mut usize,
        end: Instant,
    ) {
        if needs.is_empty() {
            if remaining.iter().all(|n| *n == 0) {
                found.push(path.clone())
            }
            return;
        }
        let n = needs[0].1;
        for i in 0..remaining.len() {
            if *budget == 0 || found.len() > 1 || Instant::now() >= end {
                return;
            }
            if remaining[i].signum() != n.signum() || remaining[i].abs() < n.abs() {
                continue;
            }
            *budget -= 1;
            remaining[i] -= n;
            path.push(i);
            solve(&needs[1..], remaining, path, found, budget, end);
            path.pop();
            remaining[i] += n
        }
    }
    let mut answers = vec![];
    let mut budget = search::MITM_ITERATION_LIMIT;
    solve(
        &needs,
        &mut remaining,
        &mut vec![],
        &mut answers,
        &mut budget,
        end,
    );
    if budget == 0 || Instant::now() >= end || answers.is_empty() {
        return None;
    }
    let mut out = vec![];
    let mut rem = r.iter().map(Line::net).collect::<Vec<_>>();
    let why = if answers.len() == 1 {
        "辅助核算与差额核对"
    } else {
        "汇总归属待核实"
    };
    let assigned = needs
        .iter()
        .zip(&answers[0])
        .map(|(&(k, n), &idx)| (k, (shared[idx], n)))
        .collect::<BTreeMap<_, _>>();
    for (k, g) in groups.iter_mut().enumerate() {
        if let Some(&(j, n)) = assigned.get(&k) {
            g.push(j);
            rem[j] = n
        }
        let (mut dr, mut cr): (Vec<_>, Vec<_>) = g.iter().copied().partition(|&i| r[i].dr != 0);
        dr.sort_by_key(|&i| !matches!(r[i].name.as_str(), "合同负债" | "预收账款"));
        cr.sort_by_key(|&i| !r[i].name.ends_with("收入"));
        for &i in &dr {
            for &j in &cr {
                if Instant::now() >= end {
                    return None;
                }
                if rem[i] == 0 {
                    break;
                }
                if rem[j] == 0 {
                    continue;
                }
                if rem[i].signum() == rem[j].signum() {
                    return None;
                }
                let a = rem[i].signum() * rem[i].abs().min(rem[j].abs());
                out.push(Edge {
                    i,
                    j,
                    a,
                    b: -a,
                    why,
                });
                rem[i] -= a;
                rem[j] += a
            }
        }
        if g.iter().any(|&i| rem[i] != 0) {
            return None;
        }
    }
    Some(out)
}
pub(super) fn closing_sides(
    r: &[Line],
    g: &[usize],
    end: Instant,
    checked: bool,
) -> Option<Vec<Edge>> {
    let mut out = vec![];
    let (es, ps): (Vec<_>, Vec<_>) = g.iter().copied().partition(|&i| equity(&r[i].name));
    for (eq, mut pl) in crate::closing::sides(r, &es, &ps)? {
        if let [j] = eq[..] {
            for i in pl {
                let a = r[i].net();
                out.push(Edge {
                    i,
                    j,
                    a,
                    b: a.checked_neg()?,
                    why: if conflict(&r[i], &r[j]) {
                        "辅助对象冲突待核实"
                    } else {
                        "双向损益结转核对"
                    },
                });
            }
            continue;
        }
        let mut rem = eq.iter().map(|&i| -r[i].net()).collect::<Vec<_>>();
        let total = rem.iter().map(|&n| n as i128).sum::<i128>();
        if total != pl.iter().map(|&i| r[i].net() as i128).sum::<i128>() {
            return None;
        }
        pl.sort_by_key(|&i| r[i].net().signum() as i128 == total.signum());
        for i in pl {
            let mut left = r[i].net();
            while left != 0 {
                if !checked && Instant::now() >= end {
                    return None;
                }
                let k = (0..eq.len()).min_by_key(|&k| {
                    let j = eq[k];
                    (
                        rem[k].signum() != left.signum(),
                        conflict(&r[i], &r[j]),
                        r[i].memo != r[j].memo,
                        rem[k] != left,
                        std::cmp::Reverse(rem[k].unsigned_abs()),
                    )
                })?;
                let j = eq[k];
                let a = if rem[k].signum() == left.signum() {
                    left.signum() * left.abs().min(rem[k].abs())
                } else {
                    left
                };
                out.push(Edge {
                    i,
                    j,
                    a,
                    b: -a,
                    why: if conflict(&r[i], &r[j]) {
                        "辅助对象冲突待核实"
                    } else {
                        "双向损益结转核对"
                    },
                });
                rem[k] = rem[k].checked_sub(a)?;
                left -= a
            }
        }
        if rem.iter().any(|&n| n != 0) {
            return None;
        }
    }
    Some(out)
}
