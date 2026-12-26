use super::View;
use serde::Serialize;

// 起行、起列、止行、止列，均从零开始，含两端。
pub type Rect = [usize; 4];
#[derive(Default, Serialize, Debug)]
pub struct Stats {
    pub count: usize,
    pub numbers: usize,
    pub sum: i64,
    pub avg: Option<f64>,
    pub min: Option<i64>,
    pub max: Option<i64>,
    pub lines: usize,
}

impl View {
    // 用矩形边界切分行段，重叠的格子只计算一次。
    fn bands(&self, rects: &[Rect]) -> Result<Vec<(usize, usize, u16)>, String> {
        if rects.is_empty() || rects.len() > 256 {
            return Err("请选择 1 至 256 个区域".into());
        }
        let mut edges = Vec::new();
        for &[a, b, c, d] in rects {
            if a > c || c >= self.ids.len() || b > d || d >= 10 {
                return Err("选区越界".into());
            }
            edges.extend([a, c + 1]);
        }
        edges.sort_unstable();
        edges.dedup();
        let mut bands = Vec::new();
        for pair in edges.windows(2) {
            let mut mask = 0;
            for &[a, b, c, d] in rects {
                if a <= pair[0] && pair[0] <= c {
                    mask |= (2 << d) - (1 << b)
                }
            }
            if mask != 0 {
                bands.push((pair[0], pair[1], mask))
            }
        }
        Ok(bands)
    }
    pub fn stats(&self, rects: &[Rect]) -> Result<Stats, String> {
        let mut s = Stats::default();
        for (a, end, mask) in self.bands(rects)? {
            s.lines += end - a;
            s.count += (end - a) * (mask & !(3 << 6)).count_ones() as usize;
            if mask & (3 << 6) == 0 {
                continue;
            }
            for &id in &self.ids[a..end] {
                let row = &self.rows[id as usize];
                let col = if row.debit { 6 } else { 7 };
                if mask & (1 << col) != 0 {
                    let n = row.cents as i64;
                    s.sum += n;
                    s.numbers += 1;
                    s.min = Some(s.min.map_or(n, |v| v.min(n)));
                    s.max = Some(s.max.map_or(n, |v| v.max(n)));
                }
            }
        }
        s.count += s.numbers;
        if s.numbers > 0 {
            s.avg = Some(s.sum as f64 / s.numbers as f64)
        }
        Ok(s)
    }

    // 前端一次只取一块，取消后不再调取，也不会提交残缺内容。
    pub fn tsv(&self, rects: &[Rect], mut skip: usize, mut limit: usize) -> Result<String, String> {
        if !(1..=8192).contains(&limit) {
            return Err("复制块大小无效".into());
        }
        let bands = self.bands(rects)?;
        let cols = bands.iter().fold(0, |acc, b| acc | b.2);
        let mut out = String::new();
        for (a, end, mask) in bands {
            if skip >= end - a {
                skip -= end - a;
                continue;
            }
            for &id in self.ids[a + skip..end].iter().take(limit) {
                let mut first = true;
                for c in 0..10 {
                    if cols & (1 << c) == 0 {
                        continue;
                    }
                    if !first {
                        out.push('\t')
                    }
                    first = false;
                    if mask & (1 << c) != 0 {
                        let text = self.rows[id as usize].cell(id, self.year, c);
                        out.push_str(&text);
                    }
                }
                out.push_str("\r\n");
                limit -= 1;
            }
            if limit == 0 {
                break;
            }
            skip = 0;
        }
        Ok(out)
    }
}
