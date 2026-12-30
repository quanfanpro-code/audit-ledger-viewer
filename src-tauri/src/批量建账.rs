use super::*;
use std::{collections::BTreeSet, fs, path::Path};

#[derive(Default)]
pub(super) struct Generation {
    source: PathBuf,
    parent: PathBuf,
    output: PathBuf,
    units: Vec<PathBuf>,
    done: BTreeSet<usize>,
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
                    .set_title("选择按主体分文件夹的账表总目录")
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
        let mut units = Vec::new();
        let mut names = Vec::new();
        for p in entries(&self.source)? {
            if !p.is_dir() {
                continue;
            }
            let n = name(&p)?;
            if entries(&p).is_ok_and(|paths| !paths.iter().any(|f| f.is_file() && supported(f))) {
                continue;
            }
            names.push(n.to_owned());
            units.push(p);
        }
        ensure!(
            !units.is_empty(),
            "没有找到含账表文件的主体子目录，请选择上一级总目录"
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
            name(self.units.get(i).context("找不到主体目录")?)?,
        )
    }
    pub(super) fn completed(&self, i: usize) -> Result<PathBuf> {
        ensure!(self.done.contains(&i), "账套尚未生成");
        self.target(i)
    }
    fn generate(&mut self, i: usize) -> Value {
        let mut run = || -> Result<Value> {
            let target = self.target(i)?;
            ensure!(!target.try_exists()?, "目标文件已存在，未覆盖");
            let result = generate(&self.units[i], &target)?;
            if result["ok"] == true {
                self.done.insert(i);
            }
            Ok(result)
        };
        run().unwrap_or_else(|e| json!({"error":format!("{e:#}")}))
    }
}

fn generate(unit: &Path, target: &Path) -> Result<Value> {
    let mut sheets = vec![];
    let mut notes = vec![];
    for file in entries(unit)? {
        if !file.is_file() || !supported(&file) {
            continue;
        }
        sheets.extend(
            read::read_book(&file, true).with_context(|| format!("无法读取 {}", file.display()))?,
        );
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
    let files = batch
        .cards
        .iter()
        .filter(|c| !c.kind.is_empty() && c.error.is_empty())
        .map(|c| &c.file)
        .collect::<BTreeSet<_>>()
        .len();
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
