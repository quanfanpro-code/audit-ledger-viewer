use super::*;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
    path::Path,
};

const BUSY: &str = "这套账已在其他窗口打开";
#[link(name = "kernel32")]
extern "system" {
    fn CreateEventW(
        attributes: *const (),
        manual: i32,
        initial: i32,
        name: *const u16,
    ) -> RawHandle;
    fn OpenEventW(access: u32, inherit: i32, name: *const u16) -> RawHandle;
    fn GetFileInformationByHandleEx(
        file: RawHandle,
        class: i32,
        data: *mut FileId,
        len: u32,
    ) -> i32;
}
#[repr(C)]
#[derive(Default)]
struct FileId {
    volume: u64,
    id: [u8; 16],
}

fn marker(name: &str) -> Result<(OwnedHandle, bool)> {
    let wide: Vec<_> = name.encode_utf16().chain([0]).collect();
    // 创建和判断是否已存在必须是同一步，不能依赖菜单上次看到的状态。
    unsafe {
        let raw = CreateEventW(std::ptr::null(), 1, 0, wide.as_ptr());
        let err = std::io::Error::last_os_error();
        if raw.is_null() {
            return Err(err.into());
        }
        Ok((
            OwnedHandle::from_raw_handle(raw),
            err.raw_os_error() != Some(183),
        ))
    }
}
fn id(file: &File) -> Result<String> {
    let mut info = FileId::default();
    // FileIdInfo 同时提供卷序列号和文件标识，同一文件的不同路径共用一个标记。
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            18,
            &mut info,
            std::mem::size_of::<FileId>() as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(format!(
        "Local\\AuditLedger-{:x}-{:032x}",
        info.volume,
        u128::from_ne_bytes(info.id)
    ))
}
fn occupied(key: &str) -> bool {
    let wide: Vec<_> = key.encode_utf16().chain([0]).collect();
    unsafe {
        let handle = OpenEventW(0x00100000, 0, wide.as_ptr());
        if handle.is_null() {
            return std::io::Error::last_os_error().raw_os_error() != Some(2);
        }
        drop(OwnedHandle::from_raw_handle(handle));
        true
    }
}
pub(super) struct Lease {
    pub key: String,
    _handle: OwnedHandle,
}
impl Lease {
    pub fn acquire(key: String) -> Result<Self> {
        let (handle, free) = marker(&key)?;
        ensure!(free, "{BUSY}");
        Ok(Self {
            key,
            _handle: handle,
        })
    }
}
#[derive(Default)]
pub(super) struct Window {
    pub folder: PathBuf,
    pub previous: PathBuf,
    settings: PathBuf,
    first: bool,
    _running: Option<OwnedHandle>,
}
fn is_book(p: &Path) -> bool {
    p.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("auditbook"))
}
pub(super) fn file_key(path: &Path, new: bool) -> Result<String> {
    let f = if new {
        File::create_new(path)?
    } else {
        File::open(path).context("无法打开账套，请检查文件和访问权限")?
    };
    id(&f)
}
impl Window {
    fn start(settings: PathBuf, group: &str) -> Result<Self> {
        let (running, first) = marker(group)?;
        let mut state = Self {
            settings,
            first,
            _running: Some(running),
            ..Default::default()
        };
        state.folder = state.load("上次账套目录");
        Ok(state)
    }
    fn load(&self, name: &str) -> PathBuf {
        let read = || -> Result<PathBuf> {
            let mut f = File::open(self.settings.join(name))?;
            f.lock_shared()?;
            let mut path = String::new();
            f.read_to_string(&mut path)?;
            Ok(path.into())
        };
        read().unwrap_or_default()
    }
    fn save(&self, name: &str, path: &Path) -> Result<()> {
        if path.as_os_str().is_empty() || self.settings.as_os_str().is_empty() {
            return Ok(());
        }
        fs::create_dir_all(&self.settings)?;
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.settings.join(name))?;
        file.lock()?;
        file.rewind()?;
        file.write_all(path.to_string_lossy().as_bytes())?;
        let length = file.stream_position()?;
        file.set_len(length)?;
        Ok(())
    }
    pub fn startup(&mut self) -> Result<Option<PathBuf>> {
        if let Some(path) = std::env::args_os()
            .nth(1)
            .map(PathBuf::from)
            .filter(|p| is_book(p))
        {
            if spawned() {
                self.folder = path.parent().unwrap_or(Path::new("")).into()
            }
            return Ok(Some(path));
        }
        if !std::mem::take(&mut self.first) {
            return Ok(None);
        }
        let last = self.load("上次账套");
        Ok(is_book(&last).then_some(last))
    }
    pub fn choose(&mut self) -> Result<Value> {
        let Some(dir) = rfd::FileDialog::new()
            .set_title("打开存放账套文件的文件夹")
            .pick_folder()
        else {
            return Ok(Value::Null);
        };
        self.folder = dir;
        self.save("上次账套目录", &self.folder)
            .context("未能记住账套目录")?;
        Ok(json!(self.folder))
    }
    pub fn resolve(&self, file: &str) -> Result<PathBuf> {
        let p = Path::new(file);
        ensure!(
            self.folder.is_absolute()
                && p.file_name() == Some(p.as_os_str())
                && is_book(p)
                && !file.contains(':'),
            "请选择列表中的账套"
        );
        let path = self.folder.join(file);
        ensure!(path.is_file(), "账套文件已移走，请重新选择");
        Ok(path)
    }
    pub fn list(&self, current: Option<&Lease>) -> Result<Value> {
        let mut items = vec![];
        if !self.folder.as_os_str().is_empty() {
            for entry in
                fs::read_dir(&self.folder).context("文件夹不可用，请从账套操作更换文件夹")?
            {
                let entry = entry?;
                let p = entry.path();
                if !is_book(&p) || !entry.file_type()?.is_file() {
                    continue;
                }
                let file = entry.file_name().to_string_lossy().to_string();
                if file.starts_with("~$") {
                    continue;
                }
                let status = match file_key(&p, false) {
                    Ok(key) if current.is_some_and(|l| l.key == key) => "当前窗口",
                    Ok(key) if occupied(&key) => "其他窗口已打开",
                    Err(_) => "不可读取",
                    _ => "",
                };
                items.push(json!({"file":file,"status":status}));
            }
        }
        items.sort_by(|a, b| a["file"].as_str().cmp(&b["file"].as_str()));
        Ok(json!(items))
    }
    pub fn launch(&self, file: &str) -> Result<Value> {
        let path = self.resolve(file)?;
        ensure!(!occupied(&file_key(&path, false)?), "{BUSY}");
        std::process::Command::new(std::env::current_exe()?)
            .arg(path)
            .arg("--book-window")
            .spawn()?;
        Ok(Value::Null)
    }
}
pub fn spawned() -> bool {
    std::env::args_os()
        .nth(2)
        .is_some_and(|v| v == "--book-window")
}
impl Desk {
    pub fn desktop() -> Result<Self> {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .context("找不到本机设置目录")?;
        let desk = Self::default();
        desk.inner.lock().unwrap().window = Window::start(
            base.join("cn.audit.ledger.viewer"),
            "Local\\AuditLedger-Running",
        )?;
        Ok(desk)
    }
    pub fn finish(&self) {
        if let Ok(mut session) = self.inner.lock() {
            let _ = session.window.save("上次账套", &session.window.previous);
            session.analysis.stop();
            self.cancel(None);
            session.db.take();
            session.lease.take();
            session.window._running.take();
        }
    }
}
#[test]
fn 账套窗口_并发抢占只有一个成功() -> Result<()> {
    let key = id(&File::open(std::env::current_exe()?)?)?;
    let ready = std::sync::Barrier::new(2);
    std::thread::scope(|s| {
        let attempt = || {
            ready.wait();
            let held = Lease::acquire(key.clone());
            ready.wait();
            held.is_ok()
        };
        let other = s.spawn(attempt);
        assert_ne!(attempt(), other.join().unwrap());
    });
    assert!(!occupied(&key));
    Ok(())
}
#[test]
fn 账套窗口_按退出顺序恢复并保留独立目录() -> Result<()> {
    let group = format!("Local\\LedgerTest-{}", std::process::id());
    let dir = std::env::current_dir()?
        .join("target")
        .join(format!("恢复-{}", std::process::id()));
    let a = Window::start(dir.clone(), &group)?;
    let b = Window::start(dir.clone(), &group)?;
    assert!(a.first && !b.first);
    b.save("上次账套", Path::new("乙.auditbook"))?;
    a.save("上次账套目录", &dir)?;
    drop(b);
    a.save("上次账套", Path::new("甲.auditbook"))?;
    drop(a);
    let mut last = Window::start(dir.clone(), &group)?;
    assert_eq!(last.folder, dir);
    assert_eq!(last.startup()?, Some(PathBuf::from("甲.auditbook")));
    assert_eq!(last.startup()?, None);
    Ok(())
}

#[test]
fn 验收修复_本会话占用标记阻止重复打开() -> Result<()> {
    let key = id(&File::open("Cargo.toml")?)?;
    let local = format!("Local\\{}", key.split_once('\\').unwrap().1);
    let _lease = Lease::acquire(local)?;
    assert!(occupied(&key));
    Ok(())
}
