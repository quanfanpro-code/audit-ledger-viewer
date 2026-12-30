use super::*;
use std::{collections::BTreeSet, fs, path::Path};

#[derive(Default)]
pub(super) struct Generation {
    source: PathBuf,
    parent: PathBuf,
    output: PathBuf,
    units: Vec<Unit>,
    done: BTreeSet<usize>,
}

#[derive(Default)]
struct Unit {
    name: String,
    files: Vec<PathBuf>,
    result: Option<Value>,
    id: Identity,
}
#[derive(Default, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Identity {
    org: String,
    book: String,
    code: String,
}
impl Identity {
    fn matches(&self, other: &Self) -> bool {
        let same = |a: &str, b: &str| a.is_empty() || b.is_empty() || a == b;
        !self.org.is_empty()
            && self.org == other.org
            && same(&self.book, &other.book)
            && same(&self.code, &other.code)
    }
    fn title(&self) -> String {
        let mut n = self.org.clone();
        if !self.code.is_empty() {
            n = format!("{}_{}", self.code, n);
        }
        if !self.book.is_empty() && !n.ends_with(&self.book) {
            n.push('-');
            n.push_str(&self.book);
        }
        n.replace(|c: char| c.is_control() || r#"\/:*?"<>|"#.contains(c), "_")
            .trim_end_matches([' ', '.'])
            .to_string()
    }
}
fn identity(c: &Connection, files: &[PathBuf]) -> Result<Option<Identity>> {
    let mut id = Identity::default();
    let mut found = false;
    for p in files {
        for mut s in read::read_book(p, true)? {
            if s.rows.is_empty() || s.optional {
                continue;
            }
            // 扫描只用表内身份。正式导入另读原文件，仍保留文件名和来源。
            s.file.clear();
            let original = importer::mapping::identify(c, &s, 0, 0, true)?;
            if original.kind.is_empty() {
                continue;
            }
            found = true;
            importer::read_identity(&original, &s, &mut id.org, &mut id.book, &mut id.code)?;
        }
    }
    Ok(found.then_some(id))
}
fn scan(source: &Path) -> Result<Vec<Unit>> {
    let mut units = vec![];
    let mut loose = vec![];
    for p in entries(source)? {
        if p.is_file() {
            if supported(&p) {
                loose.push(p)
            }
            continue;
        }
        let mut unit = Unit {
            name: name(&p)?.to_owned(),
            ..Default::default()
        };
        match entries(&p) {
            Ok(paths) => {
                unit.files = paths
                    .into_iter()
                    .filter(|f| f.is_file() && supported(f))
                    .collect();
                if unit.files.is_empty() {
                    continue;
                }
            }
            Err(e) => unit.result = Some(json!({"error":e.to_string()})),
        }
        units.push(unit);
    }
    if loose.is_empty() {
        return Ok(units);
    }
    // 一次只读取一个文件来辨认归属，不在内存中积压整批账表。
    let c = db::temporary_book()?;
    let mut groups = std::collections::BTreeMap::<Identity, Vec<PathBuf>>::new();
    let mut other = vec![];
    for file in loose {
        let result = match identity(&c, std::slice::from_ref(&file)) {
            Ok(Some(id)) if !id.org.is_empty() => {
                groups.entry(id).or_default().push(file);
                continue;
            }
            Ok(None) => json!({"skipped":true,"note":"没有业务账表"}),
            Ok(Some(_)) => {
                json!({"unassigned":true,"note":"未找到明确的公司信息，请放入对应主体文件夹"})
            }
            Err(e) => json!({"unassigned":true,"note":format!("请检查文件及所属主体：{e:#}")}),
        };
        other.push(Unit {
            name: name(&file)?.to_owned(),
            result: Some(result),
            ..Default::default()
        });
    }
    if !groups.is_empty() {
        for unit in &mut units {
            if let Ok(Some(mut id)) = identity(&c, &unit.files) {
                if id.org.is_empty() {
                    id.org = unit.name.clone()
                }
                unit.id = id;
            }
        }
    }
    // 先看全批的明确身份。缺少账簿的记录不能在同名多账簿之间任选其一。
    let keys: Vec<_> = groups
        .keys()
        .chain(units.iter().map(|u| &u.id))
        .cloned()
        .collect();
    let mut used: BTreeSet<_> = units.iter().map(|u| u.name.to_lowercase()).collect();
    for (id, files) in groups {
        let candidates: Vec<_> = units.iter_mut().filter(|u| id.matches(&u.id)).collect();
        let ambiguous = |key: &Identity| {
            let mut books = BTreeSet::new();
            let mut codes = BTreeSet::new();
            for k in keys.iter().filter(|k| key.matches(k)) {
                if !k.book.is_empty() {
                    books.insert(&k.book);
                }
                if !k.code.is_empty() {
                    codes.insert(&k.code);
                }
            }
            books.len() > 1 || codes.len() > 1
        };
        if candidates.len() > 1
            || ambiguous(&id)
            || candidates.first().is_some_and(|u| ambiguous(&u.id))
        {
            for file in files {
                other.push(Unit{name:name(&file)?.to_owned(),result:Some(json!({"unassigned":true,"note":"存在多个可能的主体或账簿，请放入对应主体文件夹"})),..Default::default()});
            }
        } else if let Some(u) = candidates.into_iter().next() {
            u.files.extend(files);
        } else {
            let base = id.title();
            let mut title = base.clone();
            let mut i = 2;
            while !used.insert(title.to_lowercase()) {
                title = format!("{base}_{i}");
                i += 1;
            }
            units.push(Unit {
                name: title,
                files,
                id,
                result: None,
            });
        }
    }
    units.extend(other);
    Ok(units)
}

fn entries(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("无法读取目录 {}", dir.display()))?
    {
        let entry = entry?;
        let ty = entry.file_type()?;
        if ty.is_file() || ty.is_dir() && !entry.path().is_symlink() {
            paths.push(entry.path());
        }
    }
    paths.sort();
    Ok(paths)
}
fn name(path: &Path) -> Result<&str> {
    path.file_name()
        .and_then(|x| x.to_str())
        .context("目录或文件名无法识别")
}
fn supported(path: &Path) -> bool {
    if path
        .file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with("~$"))
    {
        return false;
    }
    path.extension()
        .and_then(|x| x.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "xlsx" | "xlsm" | "xlsb" | "xls" | "csv"
            )
        })
}
impl Generation {
    pub(super) fn act(&mut self, op: &str, index: usize) -> Result<Value> {
        match op {
            "bulkSource" => {
                let Some(source) = rfd::FileDialog::new()
                    .set_title("选择账表总目录（可按主体分文件夹，也可平铺或混放）")
                    .pick_folder()
                else {
                    return Ok(Value::Null);
                };
                let parent = source.parent().unwrap_or(&source).to_owned();
                *self = Self {
                    source,
                    parent,
                    ..Default::default()
                };
                Ok(json!({"source":self.source,"parent":self.parent}))
            }
            "bulkParent" => {
                if let Some(p) = rfd::FileDialog::new()
                    .set_title("选择存放新一批账套的位置")
                    .pick_folder()
                {
                    self.parent = p;
                }
                Ok(json!(self.parent))
            }
            "bulkBegin" => {
                let names = self.begin()?;
                Ok(json!({"names":names,"output":self.output}))
            }
            "bulkNext" => Ok(self.generate(index)),
            "bulkFolder" => {
                ensure!(self.output.is_dir(), "结果目录不存在");
                std::process::Command::new("explorer.exe")
                    .arg(&self.output)
                    .spawn()
                    .context("无法打开结果目录")?;
                Ok(Value::Null)
            }
            _ => anyhow::bail!("未知批量操作"),
        }
    }
    fn begin(&mut self) -> Result<Vec<String>> {
        ensure!(
            self.source.is_dir() && self.parent.is_dir(),
            "请选择账表总目录和保存位置"
        );
        let units = scan(&self.source)?;
        let names = units.iter().map(|u| u.name.clone()).collect();
        ensure!(
            !units.is_empty(),
            "总目录和下一级文件夹中没有找到支持的账表文件"
        );
        let stamp: String = Connection::open_in_memory()?.query_row(
            "SELECT strftime('%Y%m%d_%H%M%S','now','localtime')",
            [],
            |r| r.get(0),
        )?;
        for i in 0.. {
            let suffix = if i == 0 {
                String::new()
            } else {
                format!("_{i}")
            };
            let folder = self.parent.join(format!("批量账套_{stamp}{suffix}"));
            match fs::create_dir(&folder) {
                Ok(()) => {
                    self.output = folder;
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e).context("无法创建结果目录，请更换保存位置"),
            }
        }
        self.units = units;
        self.done.clear();
        Ok(names)
    }
    fn target(&self, i: usize) -> Result<PathBuf> {
        new_book_path(
            self.output.to_str().context("输出目录无效")?,
            &self.units.get(i).context("找不到主体目录")?.name,
        )
    }
    pub(super) fn completed(&self, i: usize) -> Result<PathBuf> {
        ensure!(self.done.contains(&i), "账套尚未生成");
        self.target(i)
    }
    fn generate(&mut self, i: usize) -> Value {
        let mut run = || -> Result<Value> {
            let unit = self.units.get(i).context("找不到主体目录")?;
            if let Some(result) = &unit.result {
                return Ok(result.clone());
            }
            let target = self.target(i)?;
            ensure!(!target.try_exists()?, "目标文件已存在，未覆盖");
            let result = generate(&unit.files, &target)?;
            if result["ok"] == true {
                self.done.insert(i);
            }
            Ok(result)
        };
        run().unwrap_or_else(|e| json!({"error":format!("{e:#}")}))
    }
}

fn generate(files: &[PathBuf], target: &Path) -> Result<Value> {
    let mut sheets = vec![];
    let mut notes = vec![];
    let mut ranges = vec![];
    for file in files {
        let start = sheets.len();
        sheets.extend(
            read::read_book(file, true).with_context(|| format!("无法读取 {}", file.display()))?,
        );
        ranges.push(start..sheets.len());
    }
    if sheets.is_empty() {
        return Ok(json!({"skipped":true,"note":"没有业务账表"}));
    }
    let mut c = db::temporary_book()?;
    let mut batch = Batch::new(&c, sheets)?;
    for (card, s) in batch.cards.iter().zip(&batch.sheets) {
        if card.kind.is_empty() && (!s.optional || s.notice.starts_with("无法读取")) {
            notes.push(format!("{} / {} 未识别", s.file, s.sheet))
        }
    }
    ensure!(
        batch.cards.iter().any(|card| !card.kind.is_empty()),
        "未识别到账表 {}",
        notes.join("，")
    );
    batch.preview(&mut c)?;
    for card in &batch.cards {
        if !card.error.is_empty() {
            notes.push(format!("{} / {} {}", card.file, card.sheet, card.error))
        }
    }
    if let Some(conflicts) = batch.summary["duplicates"].as_array() {
        let mut omitted = conflicts.iter().filter(|r| r[4] == "版本冲突，暂不计入");
        if let Some(first) = omitted.next() {
            let files = first[3]
                .as_str()
                .unwrap_or_default()
                .split(',')
                .filter_map(|n| n.parse::<usize>().ok()?.checked_sub(1))
                .filter_map(|i| batch.cards.get(i))
                .map(|card| card.file.as_str())
                .collect::<BTreeSet<_>>();
            notes.push(format!(
                "{} 处版本冲突未计入统计。首处 {} {}，涉及 {}",
                1 + omitted.count(),
                first[1].as_str().unwrap_or_default(),
                first[2].as_str().unwrap_or_default(),
                files.into_iter().collect::<Vec<_>>().join("、")
            ));
        }
    }
    // 不同目录可有同名文件，按实际文件统计，分录防重仍由试算负责。
    let files = ranges
        .into_iter()
        .filter(|range| {
            batch.cards[range.clone()]
                .iter()
                .any(|card| !card.kind.is_empty() && card.error.is_empty())
        })
        .count();
    batch.commit_with_rules(&mut c, "更新", &Default::default(), &[], false)?;
    let years = c
        .prepare("SELECT DISTINCT p/100 FROM entries WHERE p>0 ORDER BY 1")?
        .query_map([], |r| r.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let count: i64 = c.query_row("SELECT count(*) FROM entries WHERE k='J'", [], |r| r.get(0))?;
    let tmp = target.with_extension("part");
    ensure!(!tmp.try_exists()?, "存在未完成的同名文件，未覆盖");
    db::write_copy(&c, &tmp)
        .with_context(|| format!("写入或校验失败，未发布账套，临时路径 {}", tmp.display()))?;
    publish(&tmp, target)
        .with_context(|| format!("无法保存新账套，未覆盖已有文件。临时文件 {}", tmp.display()))?;
    Ok(json!({"ok":true,"files":files,"years":years,"count":count,"note":notes.join("，")}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn 批量建账_散表按单位账簿分组且不猜测() -> Result<()> {
        let root = sample();
        let unit = root.join("甲目录");
        fs::create_dir(&unit)?;
        let table = |org: &str, book: &str, year: u32| {
            format!(
                "公司名称,账簿名称,期间,科目编码,期初余额,期末余额\n{org},{book},{year}01,1002,5,5"
            )
        };
        fs::write(unit.join("原表.csv"), table("甲", "一", 2024))?;
        fs::write(root.join("续.csv"), table("甲", "一", 2025))?;
        fs::write(root.join("其他.csv"), table("甲", "二", 2026))?;
        fs::write(root.join("散表.csv"), table("乙", "", 2026))?;
        fs::write(root.join("不明确.csv"), table("甲", "", 2026))?;
        fs::write(
            root.join("无单位.csv"),
            "期间,科目编码,期初余额,期末余额\n202601,1002,1,1",
        )?;
        let mut g = Generation {
            source: root.clone(),
            parent: root.clone(),
            ..Default::default()
        };
        let names = g.begin()?;
        assert_eq!(names.len(), 5, "{names:?}");
        let mut good = 0;
        for (i, name) in names.iter().enumerate() {
            let row = g.generate(i);
            if name == "甲目录" {
                assert_eq!(row["years"], json!([2024, 2025]), "{row}");
            }
            if row["ok"] == true {
                good += 1
            } else {
                assert!(row["unassigned"] == true, "{row}");
            }
        }
        assert_eq!(good, 3);
        Ok(())
    }
    #[test]
    fn 批量建账_缺账簿须同时看目录和散表() -> Result<()> {
        let root = sample();
        let unit = root.join("甲目录");
        fs::create_dir(&unit)?;
        let write = |p, book: &str, year| {
            fs::write(
                p,
                format!(
                    "公司名称,账簿名称,期间,科目编码,期初余额,期末余额\n甲,{book},{year}01,1002,5,5"
                ),
            )
        };
        write(unit.join("原表.csv"), "一", 2024)?;
        write(root.join("不明确.csv"), "", 2025)?;
        write(root.join("另一本.csv"), "二", 2026)?;
        let units = scan(&root)?;
        assert_eq!(units.len(), 3);
        assert_eq!(units[0].files.len(), 1);
        assert!(units.iter().any(|u| u.name == "不明确.csv"
            && u.result.as_ref().is_some_and(|r| r["unassigned"] == true)));
        Ok(())
    }
    #[test]
    fn 批量建账_说明页不参与归户且不凭文件名定公司() -> Result<()> {
        let root = sample();
        let cover = root.join("封面.csv");
        let business = root.join("表.csv");
        fs::write(&cover, "公司名称,备注\n乙,封面")?;
        fs::write(
            &business,
            "公司名称,期间,科目编码,期末余额\n甲,202601,1002,5",
        )?;
        let c = db::temporary_book()?;
        assert_eq!(identity(&c, &[business, cover])?.unwrap().org, "甲");
        let p = root.join("2025年_仅文件名_科目余额表.xlsx");
        let mut w = rust_xlsxwriter::Workbook::new();
        let s = w.add_worksheet();
        s.write_row(0, 0, ["期间", "科目编码", "期末余额"])?;
        s.write_row(1, 0, ["202501", "1002", "5"])?;
        w.save(&p)?;
        assert_eq!(identity(&c, &[p])?.unwrap().org, "");
        Ok(())
    }
    #[test]
    fn 批量建账_跨目录同名表按内容防重() -> Result<()> {
        let root = sample();
        let dir = root.join("甲一");
        fs::create_dir(&dir)?;
        let data = "公司名称,账簿名称,期间,科目编码,借方发生额,期末余额\n甲,一,202501,1002,5,5";
        fs::write(dir.join("同名.csv"), data)?;
        fs::write(root.join("同名.csv"), data)?;
        let units = scan(&root)?;
        assert_eq!(units.len(), 1);
        let target = root.join("甲一.auditbook");
        let result = generate(&units[0].files, &target)?;
        assert_eq!(result["ok"], true);
        assert_eq!(result["files"], 2);
        let db = db::open(&target).map_err(anyhow::Error::msg)?;
        assert_eq!(
            db.query_row("SELECT sum(dr) FROM entries WHERE k='B'", [], |r| r
                .get::<_, i64>(0))?,
            50000
        );
        Ok(())
    }
    #[test]
    fn 批量建账_冲突不掩盖也不覆盖外部文件() -> Result<()> {
        let root = sample();
        let unit = root.join("甲");
        fs::create_dir(&unit)?;
        for (file, n) in [("一", 5), ("二", 9)] {
            fs::write(
                unit.join(format!("{file}.csv")),
                format!("期间,科目编码,期初余额,期末余额\n202601,甲,{n},{n}\n202601,乙,1,1"),
            )?;
        }
        let mut g = Generation {
            source: root.clone(),
            parent: root.clone(),
            ..Default::default()
        };
        g.begin()?;
        let row = g.generate(0);
        assert!(
            row["note"].as_str().unwrap_or_default().contains("冲突"),
            "{row}"
        );
        g.begin()?;
        let out = g.target(0)?;
        fs::write(&out, b"old")?;
        assert!(g.generate(0)["error"].is_string());
        assert_eq!(fs::read(&out)?, b"old");
        assert!(g.completed(0).is_err());
        Ok(())
    }
    #[test]
    fn 批量建账_两个主体不可混在同一套() -> Result<()> {
        let root = sample();
        let unit = root.join("混放");
        fs::create_dir(&unit)?;
        fs::write(
            unit.join("异主体.csv"),
            "公司名称,期间,科目编码,期初余额,期末余额\n甲,202601,1001,1,1\n乙,202601,1002,2,2",
        )?;
        let mut g = Generation {
            source: root.clone(),
            parent: root.clone(),
            ..Default::default()
        };
        g.begin()?;
        let row = g.generate(0);
        assert!(
            row["error"].as_str().unwrap_or_default().contains("主体"),
            "{row}"
        );
        assert!(!g.target(0)?.exists());
        Ok(())
    }
    fn sample() -> PathBuf {
        let p = std::env::current_dir().unwrap().join(format!(
            "target/批量建账-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&p).unwrap();
        p
    }
    #[test]
    fn 批量建账_两年一套坏文件隔离再次生成不覆盖() -> Result<()> {
        let root = sample();
        for name in ["甲", "乙", "清洗核对"] {
            fs::create_dir(root.join(name))?;
        }
        for year in [2025, 2026] {
            fs::write(root.join(format!("甲/{year}年_余额.csv")),format!("期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n{year}01,1002,银行存款,5,10,0,15"))?;
        }
        fs::write(root.join("乙/坏表.xlsx"), b"bad")?;
        fs::write(
            root.join("清洗核对/账.csv"),
            "日期,凭证号,科目编码,借方金额,贷方金额\n2025-05-01,记1,1002,1,0",
        )?;
        let mut g = Generation::default();
        g.source = root.clone();
        g.parent = root.clone();
        let names = g.begin()?;
        assert_eq!(names.len(), 3);
        for (i, n) in names.iter().enumerate() {
            let row = g.generate(i);
            if n == "乙" {
                assert!(row["error"].as_str().unwrap().contains("坏表"), "{row}");
            } else {
                assert!(row["ok"] == true, "{row}");
            }
        }
        let first = g.output.clone();
        let path = first.join("甲.auditbook");
        let data = fs::read(&path)?;
        assert!(!first.join("乙.auditbook").exists());
        assert!(first.join("清洗核对.auditbook").exists());
        assert_eq!(g.begin()?, names);
        assert_ne!(first, g.output);
        let idx = names.iter().position(|n| n == "甲").unwrap();
        assert_eq!(g.generate(idx)["years"], json!([2025, 2026]));
        assert_eq!(data, fs::read(&path)?);
        let db = db::open(&path).map_err(anyhow::Error::msg)?;
        assert_eq!(
            db.query_row("SELECT sum(dr) FROM entries WHERE k='B'", [], |r| r
                .get::<_, i64>(0))?,
            200000
        );
        Ok(())
    }
    #[test]
    fn 批量建账_清洗资料看内容且保留同目录真账() -> Result<()> {
        let root = sample();
        let unit = root.join("资料");
        fs::create_dir(&unit)?;
        let mut w = rust_xlsxwriter::Workbook::new();
        w.add_worksheet()
            .set_name("清洗结果核对")?
            .write_string(0, 0, "年度报告")?
            .write_row(
                1,
                0,
                [
                    " 范围 ",
                    "项目",
                    "原表或来源",
                    "清洗结果",
                    "差额",
                    "核对口径",
                ],
            )?;
        let mut separate = rust_xlsxwriter::Workbook::new();
        separate
            .add_worksheet()
            .set_name("转换规则")?
            .write_row(
                0,
                0,
                ["科目编码", "科目名称", "选定维度", "规则依据", "限定公司"],
            )?
            .write_row(1, 0, ["1002", "银行存款", "银行", "说明", "甲"])?;
        separate.save(unit.join("分开核对.xlsx"))?;
        w.save(unit.join("普通名称.xlsx"))?;
        let mut g = Generation {
            source: root.clone(),
            parent: root.clone(),
            ..Default::default()
        };
        g.begin()?;
        assert_eq!(g.generate(0)["skipped"], true);
        assert!(!g.output.join("资料.auditbook").exists());
        fs::write(
            unit.join("余额.csv"),
            "科目编码,科目名称,期初余额,期末余额\n1002,银行存款,1,1",
        )?;
        let mut mixed = rust_xlsxwriter::Workbook::new();
        mixed.add_worksheet().set_name("清洗结果核对")?.write_row(
            0,
            0,
            ["范围", "项目", "原表或来源", "清洗结果", "差额", "核对口径"],
        )?;
        mixed
            .add_worksheet()
            .set_name("分户目录")?
            .write_row(0, 0, ["日期", "凭证号", "科目编码", "借方金额", "贷方金额"])?
            .write_row(1, 0, ["2025-05-01", "记1", "1002", "1", "0"])?;
        mixed.save(unit.join("混放.xlsx"))?;
        g.begin()?;
        let row = g.generate(0);
        assert_eq!(row["files"], 2, "{row}");
        assert_eq!(row["count"], 1, "{row}");
        assert_eq!(row["note"], "", "{row}");
        Ok(())
    }
}
