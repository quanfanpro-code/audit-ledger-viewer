use super::*;
use std::time::Instant;

fn request(size: u32) -> Query {
    Query {
        size,
        year: 2026,
        from: 1,
        to: 12,
        ..Default::default()
    }
}

#[test]
fn performance() {
    for n in [50_000, 500_000, 2_500_000] {
        let clock = Instant::now();
        let rows = generate(n, 2026).unwrap();
        let weak = Arc::downgrade(&rows);
        let gen = clock.elapsed();
        let clock = Instant::now();
        let v = View::select(rows.clone(), &request(n)).unwrap();
        let index = clock.elapsed();
        let clock = Instant::now();
        let mut page = Vec::new();
        for i in 0..100 {
            page = std::hint::black_box(v.page(i * (n as usize - 128) / 99, 128).unwrap());
        }
        let read = clock.elapsed() / 100;
        assert_eq!(page.last().unwrap()[2], format!("记-{:07}", n / 2));
        let clock = Instant::now();
        let t = v.summary();
        let total = clock.elapsed();
        assert_eq!(t.count, n as usize);
        assert_eq!(t.debit, t.credit);
        let clock = Instant::now();
        let hit = View::select(
            rows.clone(),
            &Query {
                include: "销售".into(),
                exclude: "回款".into(),
                prefix: "6001".into(),
                sort: vec![(7, true), (0, false)],
                ..request(n)
            },
        )
        .unwrap();
        let filter = clock.elapsed();
        assert_eq!(hit.ids.len(), n as usize / 4);
        for pair in hit.ids.windows(2) {
            let a = &rows[pair[0] as usize];
            let b = &rows[pair[1] as usize];
            assert!(a.cents > b.cents || (a.cents == b.cents && a.day <= b.day));
        }
        let clock = Instant::now();
        let stats = v.stats(&[[0, 0, n as usize - 1, 9]]).unwrap();
        let stat = clock.elapsed();
        assert_eq!(stats.sum, t.debit + t.credit);
        assert_eq!(stats.numbers, n as usize);
        let clock = Instant::now();
        drop((v, hit, rows));
        let free = clock.elapsed();
        assert!(weak.upgrade().is_none());
        println!("{n} 行 生成 {gen:?} 建索引 {index:?} 每页 {read:?} 中文筛排 {filter:?} 命中 {} 借贷汇总 {total:?} 各 {} 分 全选统计 {stat:?} 释放 {free:?}",n/4,t.debit);
    }
}
#[test]
fn overlap_copy_and_reject() {
    let rows = generate(50000, 2026).unwrap();
    let view = View::select(rows, &request(50000)).unwrap();
    let rects = [[0, 4, 3, 7], [0, 6, 1, 7]];
    let s = view.stats(&rects).unwrap();
    assert_eq!((s.count, s.numbers, s.lines), (12, 4, 4));
    assert_eq!(s.avg, Some(s.sum as f64 / 4.0));
    assert_eq!(s.min.unwrap() + s.max.unwrap(), s.sum / 2);
    let tsv = view.tsv(&rects, 0, 4).unwrap();
    assert_eq!(
        tsv,
        view.tsv(&rects, 0, 2).unwrap() + &view.tsv(&rects, 2, 2).unwrap()
    );
    assert!(tsv.lines().any(|s| s.starts_with("01020101\t")) && !tsv.contains('\u{200b}'));
    assert!(!tsv.contains('='));
    assert!(view.stats(&[[0, 0, 50000, 9]]).is_err());
    assert!(view.page(usize::MAX, 100).is_err());
    assert!(view.tsv(&rects, 0, 9000).is_err());
    assert!(generate(2500001, 2026).is_err());
}
#[test]
fn period_prefix_and_original_order() {
    let r = generate(50000, 2026).unwrap();
    let q = Query {
        from: 3,
        to: 3,
        prefix: "0102".into(),
        exclude: "回款".into(),
        ..request(50000)
    };
    let v = View::select(r, &q).unwrap();
    assert!(v.ids.len() > 1 && v.ids.windows(2).all(|p| p[0] < p[1]));
    for row in v.page(0, 200).unwrap() {
        assert!(
            row[0].starts_with("2026-03") && row[4].starts_with("0102") && !row[3].contains("回款")
        )
    }
}
