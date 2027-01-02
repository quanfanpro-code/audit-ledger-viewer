// 账龄分档：底层按天，期限上限递增，末档不封顶，边界点归前档。
// 默认六档 0–365、366–730、731–1095、1096–1460、1461–1825、1826 天及以上（365 天一年）。
// limits 为空时整表只有一档“不限账龄”；落档用 partition_point，不逐批构建区间。

use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

pub const DEFAULT_LIMITS: [i64; 5] = [365, 730, 1095, 1460, 1825];

/// 分档配置：limits 为各档上限天数（升序、严格递增、可为空=一档不限），末档自动不封顶。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Buckets {
    pub limits: Vec<i64>,
}

impl Buckets {
    pub fn from_limits(limits: &[i64]) -> Result<Self> {
        ensure!(
            limits.iter().all(|hi| (1..=36500).contains(hi)),
            "分档上限必须为 1 到 36500 的整数天数"
        );
        ensure!(
            limits.windows(2).all(|w| w[0] < w[1]),
            "分档上限必须按天数递增且不重复"
        );
        Ok(Self { limits: limits.to_vec() })
    }
    #[cfg(test)]
    pub fn default_six() -> Self {
        Self { limits: DEFAULT_LIMITS.to_vec() }
    }
    /// 有效区间：第 i 档从上一档上限+1 开始，末档开口到无穷大，边界点归前档。
    pub fn ranges(&self) -> Vec<(i64, i64)> {
        let mut out = Vec::with_capacity(self.limits.len() + 1);
        let mut lo = 0;
        for &hi in &self.limits {
            out.push((lo, hi));
            lo = hi + 1;
        }
        out.push((lo, i64::MAX));
        out
    }
    /// 档数：上限个数 + 1（末档开口）。
    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.limits.len() + 1
    }
    /// 精确天数落档；负天数与 0 归第一档，超过末档上限归末档（超长历史归末档）。
    pub fn find(&self, days: i64) -> usize {
        // 边界点归前档：days == limits[i] 落第 i 档，故按“上限 < days”计数。
        self.limits.partition_point(|&hi| hi < days)
    }
    /// 期初指定档整档顺延：区间各加实际经过天数，与多个结果档相交时取较老的一档。
    pub fn find_oldest_overlap(&self, shifted_lo: i64, shifted_hi: i64) -> usize {
        let mut hit = None;
        let mut lo = 0;
        for (i, &hi) in self.limits.iter().enumerate() {
            if shifted_lo.max(lo) <= shifted_hi.min(hi) {
                hit = Some(i);
            }
            lo = hi + 1;
        }
        if shifted_lo.max(lo) <= shifted_hi {
            hit = Some(self.limits.len());
        }
        hit.unwrap_or_else(|| self.find(shifted_hi))
    }
    /// 各档显示区间文本（共 N+1 个，末档“X天以上”）。
    pub fn labels(&self) -> Vec<String> {
        let mut labels = Vec::with_capacity(self.limits.len() + 1);
        let mut lo = 0;
        for &hi in &self.limits {
            labels.push(format!("{lo}–{hi}天"));
            lo = hi + 1;
        }
        labels.push(format!("{lo}天以上"));
        labels
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn 边界归前档与末档() {
        let b = Buckets::default_six();
        assert_eq!(b.count(), 6);
        assert_eq!(b.find(0), 0);
        assert_eq!(b.find(365), 0); // 365 天归第一档
        assert_eq!(b.find(366), 1); // 闰日按实际天数
        assert_eq!(b.find(730), 1);
        assert_eq!(b.find(731), 2);
        assert_eq!(b.find(1095), 2);
        assert_eq!(b.find(1096), 3);
        assert_eq!(b.find(1825), 4);
        assert_eq!(b.find(1826), 5); // 1826 天必须归下标 5，不与 1461–1825 混同
        assert_eq!(b.find(100000), 5);
        assert_eq!(b.find(-1), 0); // 负天数归第一档
    }
    #[test]
    fn 顺延取最老相交档() {
        let b = Buckets::default_six();
        // 期初“1年以内”(0–365) 已过 400 天 → 365+400=765，与 366–730、731–1095 相交，整体归更老档 2。
        assert_eq!(b.find_oldest_overlap(400, 765), 2);
        // 全部落在末档之外仍归末档。
        assert_eq!(b.find_oldest_overlap(5000, 5200), 5);
        // 只与末档相交。
        assert_eq!(b.find_oldest_overlap(1826, 1900), 5);
        // 不与任何档相交时按上限端点落档。
        assert_eq!(b.find_oldest_overlap(766, 900), 2);
    }
    #[test]
    fn 自定义档与非法配置() {
        let b = Buckets::from_limits(&[90, 180]).unwrap();
        assert_eq!(b.find(90), 0);
        assert_eq!(b.find(91), 1);
        assert_eq!(b.find(181), 2);
        assert!(Buckets::from_limits(&[180, 90]).is_err());
        // 空数组=一档不限；上限 1 至 36500 合法；负上限、重复、i64::MAX 拒绝。
        let one = Buckets::from_limits(&[]).unwrap();
        assert_eq!(one.ranges(), vec![(0, i64::MAX)]);
        assert_eq!(one.find(0), 0);
        assert_eq!(one.find(99999), 0);
        assert_eq!(one.labels(), vec!["0天以上".to_owned()]);
        let first = Buckets::from_limits(&[1]).unwrap();
        assert_eq!(first.find(1), 0);
        assert_eq!(first.find(2), 1);
        assert_eq!(first.labels().len(), 2);
        assert!(Buckets::from_limits(&[0]).is_err());
        assert!(Buckets::from_limits(&[36501]).is_err());
        assert!(Buckets::from_limits(&[-5]).is_err());
        assert!(Buckets::from_limits(&[365, -1]).is_err());
        assert!(Buckets::from_limits(&[90, 90]).is_err());
        assert!(Buckets::from_limits(&[i64::MAX]).is_err());
    }
    #[test]
    fn 六档标签与区间数一致() {
        let b = Buckets::default_six();
        let labels = b.labels();
        assert_eq!(labels.len(), 6);
        assert_eq!(labels[0], "0–365天");
        assert_eq!(labels[4], "1461–1825天");
        assert_eq!(labels[5], "1826天以上");
        assert_eq!(b.ranges().len(), 6);
        assert_eq!(b.ranges()[5], (1826, i64::MAX));
    }
}
