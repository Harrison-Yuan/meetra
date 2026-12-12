use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

/// 用户选的数据目录这次用不了；回落到默认目录后仍然要告诉界面，
/// 否则用户会以为记录被清空了。
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum DataRootIssue {
    /// 目录不见了：外置盘没插、被删或改名。
    Missing { requested: String },
    /// 目录在但写不进去：只读卷、权限不足。
    Unwritable { requested: String, reason: String },
}

/// 会译的数据目录。设置与记录可漫游，模型、录音和日志留在本机。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    pub roaming: PathBuf,
    pub local: PathBuf,
    pub logs: PathBuf,
}

impl Paths {
    /// 按平台解析默认目录；`HUIYI_DATA` 可把设置与记录指到另一个目录（测试、演示）。
    pub fn resolve() -> Self {
        if let Some(data) = std::env::var_os("HUIYI_DATA").filter(|v| !v.is_empty()) {
            return Self::with_data_dir(PathBuf::from(data));
        }
        if let Some(root) = configured_data_root() {
            // 用户选的目录此刻用不了就退回默认目录，指针留着：
            // 外置盘插回来还能接着用，数据不会被覆盖。
            if let Some(issue) = unavailable_reason(&root) {
                let _ = DATA_ROOT_ISSUE.set(Some(issue));
                return Self::platform_default();
            }
            return Self::with_data_dir(root);
        }
        Self::platform_default()
    }

    fn platform_default() -> Self {
        #[cfg(target_os = "macos")]
        {
            let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
            return Self {
                roaming: default_data_root(),
                local: default_data_root(),
                logs: home.join("Library").join("Logs").join("HuiYi"),
            };
        }
        #[cfg(not(target_os = "macos"))]
        {
            Self::with_data_dir(default_data_root())
        }
    }

    /// 设置、记录、模型和日志都放在同一个目录下，适合测试与 `HUIYI_DATA`。
    pub fn with_data_dir(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        Self {
            roaming: dir.clone(),
            local: dir.clone(),
            logs: dir.join("logs"),
        }
    }

    pub fn ensure(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.roaming)?;
        std::fs::create_dir_all(&self.local)?;
        std::fs::create_dir_all(&self.logs)?;
        std::fs::create_dir_all(self.sessions())?;
        std::fs::create_dir_all(self.models())?;
        std::fs::create_dir_all(self.recordings())?;
        Ok(())
    }

    pub fn settings_file(&self) -> PathBuf {
        self.roaming.join("settings.json")
    }

    pub fn sessions(&self) -> PathBuf {
        self.roaming.join("Sessions")
    }

    pub fn models(&self) -> PathBuf {
        self.local.join("models")
    }

    pub fn recordings(&self) -> PathBuf {
        self.local.join("recordings")
    }

    pub fn debug_log(&self) -> PathBuf {
        self.logs.join("debug.log")
    }

    pub fn session_folder(&self, id: &str) -> PathBuf {
        self.sessions().join(safe_folder_name(id))
    }
}

/// 会议 id 只允许作为单层文件夹名，避免路径穿越。
fn safe_folder_name(id: &str) -> &str {
    if id.is_empty()
        || id == "."
        || id == ".."
        || id.contains('/')
        || id.contains('\\')
        || id.contains('\0')
    {
        "_invalid"
    } else {
        id
    }
}

static PATHS: OnceLock<Paths> = OnceLock::new();

/// 本次运行有没有因为目录不可用而退回默认目录；只在解析时写一次。
static DATA_ROOT_ISSUE: OnceLock<Option<DataRootIssue>> = OnceLock::new();

/// 界面用它解释「为什么记录看起来空了」。
pub fn data_root_issue() -> Option<DataRootIssue> {
    DATA_ROOT_ISSUE.get().cloned().flatten()
}

/// 补记一条目录诊断：连回落目录都建不起来时也要能让界面看见。
pub fn record_data_root_issue(issue: DataRootIssue) {
    let _ = DATA_ROOT_ISSUE.set(Some(issue));
}

/// 目录现在能不能当数据目录用；只读检查，不会顺手创建目录。
pub fn unavailable_reason(dir: &Path) -> Option<DataRootIssue> {
    let requested = dir.to_string_lossy().into_owned();
    if !dir.is_dir() {
        return Some(DataRootIssue::Missing { requested });
    }
    probe_writable(dir)
        .err()
        .map(|reason| DataRootIssue::Unwritable { requested, reason })
}

/// 试写一个探针文件，确认目录可写（只读卷与权限问题在这里现形）。
fn probe_writable(dir: &Path) -> Result<(), String> {
    let probe = dir.join(".meetra-write-test");
    std::fs::write(&probe, b"ok").map_err(|error| format!("这个目录不可写：{error}"))?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

/// 平台默认的数据根目录；不受用户选择影响，用于展示与「恢复默认」。
pub fn default_data_root() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Library")
            .join("Application Support")
            .join("HuiYi")
    }
    #[cfg(not(target_os = "macos"))]
    {
        dirs::data_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("HuiYi")
    }
}

/// 数据目录指针文件。必须放在数据目录之外，否则改目录后读不到旧位置；
/// 单独用 Meetra 文件夹，避免和旧版 HuiYi 数据混在一起。
pub fn location_file() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Library")
            .join("Application Support")
            .join("Meetra")
            .join("location.json")
    }
    #[cfg(not(target_os = "macos"))]
    {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Meetra")
            .join("location.json")
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LocationFile {
    data_root: String,
}

/// 读指针文件里的数据目录；不存在或损坏时当作没设置过。
pub fn configured_data_root() -> Option<PathBuf> {
    let file = location_file();
    let text = std::fs::read_to_string(file).ok()?;
    parse_location(&text)
}

fn parse_location(text: &str) -> Option<PathBuf> {
    let parsed: LocationFile = serde_json::from_str(text).ok()?;
    let root = parsed.data_root.trim();
    if root.is_empty() {
        None
    } else {
        Some(PathBuf::from(root))
    }
}

/// 选择/清除数据目录。只写指针，不动数据；迁移由调用方先做。
pub fn set_configured_data_root(root: Option<&Path>) -> Result<(), String> {
    let file = location_file();
    match root {
        Some(dir) => {
            validate_data_root(dir)?;
            std::fs::create_dir_all(dir).map_err(|error| format!("无法创建目录：{error}"))?;
            probe_writable(dir)?;
            if let Some(parent) = file.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| format!("无法创建配置目录：{error}"))?;
            }
            write_location(&file, dir)
        }
        None => {
            if file.is_file() {
                std::fs::remove_file(&file).map_err(|error| format!("无法恢复默认：{error}"))?;
            }
            Ok(())
        }
    }
}

fn write_location(file: &Path, dir: &Path) -> Result<(), String> {
    let json = serde_json::to_string_pretty(&LocationFile {
        data_root: dir.to_string_lossy().into_owned(),
    })
    .map_err(|error| error.to_string())?;
    std::fs::write(file, json).map_err(|error| format!("无法保存位置：{error}"))
}

/// 明显不能用、或会把数据写进应用包里的目录直接拒绝。
pub fn validate_data_root(dir: &Path) -> Result<(), String> {
    if !dir.is_absolute() {
        return Err("请选择绝对路径的文件夹".into());
    }
    if dir
        .components()
        .any(|part| part.as_os_str().to_string_lossy().ends_with(".app"))
    {
        return Err("数据目录不能放在应用程序包（.app）里".into());
    }
    Ok(())
}

/// 把当前数据复制到新目录（旧目录保留），返回复制的字节数。
pub fn migrate_data(current: &Path, target: &Path) -> Result<u64, String> {
    let stop = AtomicBool::new(false);
    migrate_data_with_progress(current, target, &mut |_, _| {}, &stop)
}

/// 带进度与取消的迁移。`progress(已复制, 总量)` 在每个文件落盘后回调一次；
/// 取消时清掉已经复制过去的内容，让目标目录回到迁移前的空状态。
pub fn migrate_data_with_progress(
    current: &Path,
    target: &Path,
    progress: &mut dyn FnMut(u64, u64),
    cancel: &AtomicBool,
) -> Result<u64, String> {
    if current == target {
        return Ok(0);
    }
    // 防止把新目录选到旧目录里（或反过来）导致无限递归。
    if target.starts_with(current) || current.starts_with(target) {
        return Err("新目录不能和当前数据目录互相包含".into());
    }
    validate_data_root(target)?;
    std::fs::create_dir_all(target).map_err(|error| format!("无法创建目录：{error}"))?;
    // 先扫一遍拿到总量，界面才能画出真实百分比而不是「已复制多少 MB」。
    let total = copy_size(current);
    let mut bytes = 0u64;
    let outcome = copy_dir(current, target, &mut bytes, total, progress, cancel);
    if cancel.load(Ordering::Relaxed) {
        clear_dir(target);
        return Err("已取消迁移，新目录已清空".into());
    }
    outcome?;
    Ok(bytes)
}

/// 会被迁移复制的字节数（不含 `logs/`）。
fn copy_size(dir: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    for entry in entries.filter_map(Result::ok) {
        if is_skipped(&entry) {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            total += copy_size(&path);
        } else if path.is_file() {
            total += entry.metadata().map(|item| item.len()).unwrap_or(0);
        }
    }
    total
}

/// 日志不迁：新目录从重启后重新写，也避免复制正在写的文件。
fn is_skipped(entry: &std::fs::DirEntry) -> bool {
    entry.file_name().to_string_lossy() == "logs"
}

fn copy_dir(
    from: &Path,
    to: &Path,
    bytes: &mut u64,
    total: u64,
    progress: &mut dyn FnMut(u64, u64),
    cancel: &AtomicBool,
) -> Result<(), String> {
    for entry in std::fs::read_dir(from).map_err(|error| format!("无法读取 {from:?}：{error}"))? {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        let entry = entry.map_err(|error| error.to_string())?;
        if is_skipped(&entry) {
            continue;
        }
        let source = entry.path();
        let destination = to.join(entry.file_name());
        let kind = entry.file_type().map_err(|error| error.to_string())?;
        if kind.is_dir() {
            std::fs::create_dir_all(&destination)
                .map_err(|error| format!("无法创建 {destination:?}：{error}"))?;
            copy_dir(&source, &destination, bytes, total, progress, cancel)?;
        } else if kind.is_file() {
            std::fs::copy(&source, &destination)
                .map_err(|error| format!("无法复制 {source:?}：{error}"))?;
            *bytes += entry.metadata().map(|item| item.len()).unwrap_or(0);
            progress(*bytes, total);
        }
    }
    Ok(())
}

/// 清空目录内容但保留目录本身；只用于撤掉刚复制过去的数据。
fn clear_dir(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let result = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        if result.is_err() {
            crate::log::debug(format!("paths: 清理 {} 失败", path.display()));
        }
    }
}

/// 数据目录按用途的占用；界面用它说明「哪部分占地方」。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataUsage {
    pub settings: u64,
    pub sessions: u64,
    pub models: u64,
    pub recordings: u64,
    pub logs: u64,
    pub other: u64,
    pub total: u64,
}

/// 统计一个数据目录的占用。录音可能几十 GB，调用方放后台线程。
pub fn measure_usage(root: &Path) -> DataUsage {
    let mut usage = DataUsage::default();
    let Ok(entries) = std::fs::read_dir(root) else {
        return usage;
    };
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let bytes = if path.is_dir() {
            copy_size(&path)
        } else if path.is_file() {
            entry.metadata().map(|item| item.len()).unwrap_or(0)
        } else {
            continue;
        };
        match name.as_str() {
            "settings.json" => usage.settings += bytes,
            "Sessions" => usage.sessions += bytes,
            "models" => usage.models += bytes,
            "recordings" => usage.recordings += bytes,
            "logs" => usage.logs += bytes,
            _ => usage.other += bytes,
        }
    }
    usage.total = usage.settings
        + usage.sessions
        + usage.models
        + usage.recordings
        + usage.logs
        + usage.other;
    usage
}

/// 进程内共享的数据目录；首次访问时按平台解析。
pub fn paths() -> &'static Paths {
    PATHS.get_or_init(Paths::resolve)
}

/// 在启动早期固定目录；重复调用不会覆盖第一次的结果。
pub fn init_paths(value: Paths) -> &'static Paths {
    let _ = PATHS.set(value);
    paths()
}

/// 确保目录存在，并返回共享路径。
pub fn ensure_paths() -> std::io::Result<&'static Paths> {
    let p = paths();
    p.ensure()?;
    Ok(p)
}

/// 仅用于测试与诊断：判断一个路径是否在数据目录内。
pub fn is_inside(root: &Path, candidate: &Path) -> bool {
    candidate.starts_with(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_dir_override_has_expected_layout() {
        let p = Paths::with_data_dir("/tmp/huiyi-test");
        assert_eq!(
            p.settings_file(),
            PathBuf::from("/tmp/huiyi-test/settings.json")
        );
        assert_eq!(p.sessions(), PathBuf::from("/tmp/huiyi-test/Sessions"));
        assert_eq!(p.models(), PathBuf::from("/tmp/huiyi-test/models"));
        assert_eq!(
            p.debug_log(),
            PathBuf::from("/tmp/huiyi-test/logs/debug.log")
        );
    }

    #[test]
    fn unsafe_session_id_does_not_escape_root() {
        let p = Paths::with_data_dir("/tmp/huiyi-test");
        assert_eq!(p.session_folder("../../etc"), p.sessions().join("_invalid"));
    }

    #[test]
    fn location_round_trips_through_a_pointer_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("location.json");
        let root = dir.path().join("MeetraData");

        write_location(&file, &root).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("dataRoot"));
        assert_eq!(parse_location(&text), Some(root));

        // 空字符串和坏 JSON 都当作没设置过，不能把数据目录解析成相对路径。
        assert_eq!(parse_location(r#"{"dataRoot":"  "}"#), None);
        assert_eq!(parse_location("not json"), None);
    }

    #[test]
    fn app_bundles_are_not_valid_data_roots() {
        assert!(validate_data_root(Path::new("/Applications/Meetra.app/Contents/Data")).is_err());
        assert!(validate_data_root(Path::new("relative/dir")).is_err());
        assert!(validate_data_root(Path::new("/tmp/meetra-data")).is_ok());
    }

    #[test]
    fn migrating_copies_data_but_leaves_logs_behind() {
        let dir = tempfile::tempdir().unwrap();
        let current = dir.path().join("old");
        let target = dir.path().join("new");
        std::fs::create_dir_all(current.join("Sessions")).unwrap();
        std::fs::create_dir_all(current.join("logs")).unwrap();
        std::fs::write(current.join("settings.json"), b"{}").unwrap();
        std::fs::write(current.join("Sessions").join("s1.json"), b"{}").unwrap();
        std::fs::write(current.join("logs").join("debug.log"), b"log").unwrap();

        let bytes = migrate_data(&current, &target).unwrap();
        assert!(bytes > 0);
        assert!(target.join("settings.json").is_file());
        assert!(target.join("Sessions").join("s1.json").is_file());
        assert!(!target.join("logs").exists());
        // 旧目录保留，迁移只是复制。
        assert!(current.join("settings.json").is_file());
    }

    #[test]
    fn migrating_into_itself_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let current = dir.path().join("old");
        std::fs::create_dir_all(current.join("inner")).unwrap();
        assert!(migrate_data(&current, &current.join("inner")).is_err());
    }

    #[test]
    fn missing_data_dir_reports_missing_not_creates_it() {
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("usb-stick/MeetraData");
        // 外置盘没插时绝不能顺手把目录建在根卷上，那样会当成一份新数据。
        assert_eq!(
            unavailable_reason(&gone),
            Some(DataRootIssue::Missing {
                requested: gone.to_string_lossy().into_owned()
            })
        );
        assert!(!gone.exists());
    }

    #[test]
    fn migration_reports_progress_against_scanned_total() {
        let dir = tempfile::tempdir().unwrap();
        let current = dir.path().join("old");
        let target = dir.path().join("new");
        std::fs::create_dir_all(current.join("Sessions")).unwrap();
        std::fs::create_dir_all(current.join("logs")).unwrap();
        std::fs::write(current.join("settings.json"), vec![b'x'; 40]).unwrap();
        std::fs::write(current.join("Sessions").join("s1.json"), vec![b'y'; 60]).unwrap();
        std::fs::write(current.join("logs").join("debug.log"), vec![b'z'; 500]).unwrap();

        let stop = AtomicBool::new(false);
        let mut marks = Vec::new();
        let copied = migrate_data_with_progress(
            &current,
            &target,
            &mut |done, total| marks.push((done, total)),
            &stop,
        )
        .unwrap();

        // 日志不算进总量，否则进度条永远到不了 100%。
        assert_eq!(copied, 100);
        assert_eq!(marks.last(), Some(&(100, 100)));
        assert!(marks.iter().all(|(_, total)| *total == 100));
    }

    #[test]
    fn cancelling_migration_leaves_an_empty_target() {
        let dir = tempfile::tempdir().unwrap();
        let current = dir.path().join("old");
        let target = dir.path().join("new");
        std::fs::create_dir_all(current.join("Sessions")).unwrap();
        std::fs::write(current.join("settings.json"), b"{}").unwrap();
        std::fs::write(current.join("Sessions").join("s1.json"), b"{}").unwrap();

        let stop = AtomicBool::new(true);
        let error = migrate_data_with_progress(
            &current,
            &target,
            &mut |_, _| {},
            &stop,
        )
        .expect_err("取消要报错");
        assert!(error.contains("取消"));
        assert!(target.is_dir());
        assert!(std::fs::read_dir(&target).unwrap().next().is_none());
        // 旧数据不受影响。
        assert!(current.join("Sessions").join("s1.json").is_file());
    }

    #[test]
    fn usage_splits_by_what_it_costs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("Sessions")).unwrap();
        std::fs::create_dir_all(root.join("models").join("sense-voice")).unwrap();
        std::fs::create_dir_all(root.join("logs")).unwrap();
        std::fs::write(root.join("settings.json"), vec![b'a'; 10]).unwrap();
        std::fs::write(root.join("Sessions").join("s1.json"), vec![b'b'; 20]).unwrap();
        std::fs::write(
            root.join("models").join("sense-voice").join("model.onnx"),
            vec![b'c'; 30],
        )
        .unwrap();
        std::fs::write(root.join("recordings.wav"), vec![b'd'; 40]).unwrap();
        std::fs::write(root.join("logs").join("debug.log"), vec![b'e'; 50]).unwrap();

        let usage = measure_usage(root);
        assert_eq!(usage.settings, 10);
        assert_eq!(usage.sessions, 20);
        assert_eq!(usage.models, 30);
        assert_eq!(usage.recordings, 0);
        assert_eq!(usage.logs, 50);
        assert_eq!(usage.other, 40);
        assert_eq!(usage.total, 150);
    }

    #[cfg(unix)]
    #[test]
    fn unwritable_data_dir_reports_unwritable() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let readonly = dir.path().join("readonly");
        std::fs::create_dir_all(&readonly).unwrap();
        std::fs::set_permissions(&readonly, std::fs::Permissions::from_mode(0o500)).unwrap();

        // 以 root 跑测试时写探针也会成功，这种情况直接跳过。
        if std::fs::write(readonly.join("probe"), b"x").is_ok() {
            return;
        }
        assert!(matches!(
            unavailable_reason(&readonly),
            Some(DataRootIssue::Unwritable { .. })
        ));
        std::fs::set_permissions(&readonly, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(unavailable_reason(&readonly), None);
    }
}
