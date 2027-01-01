//! 界面偏好与快捷键共用的本地存储。格式由上层管理，磁盘冲突按原始字节判定，
//! 这样外部编辑器修改的空白或本版本尚未认识的字段也不会静默丢失。
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

const LIMIT: usize = 1024 * 1024;

/// 显式目录用于便携部署或隔离测试。找不到用户目录时不回退到工作流所在目录。
pub(in crate::app) fn path() -> Option<PathBuf> {
    let directory = |key: &str| {
        std::env::var_os(key)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let root = directory("BETTER_CUI_CONFIG_DIR").or_else(|| {
        #[cfg(windows)]
        let base = directory("APPDATA");
        #[cfg(not(windows))]
        let base = directory("XDG_CONFIG_HOME")
            .filter(|p| p.is_absolute())
            .or_else(|| directory("HOME").map(|p| p.join(".config")));
        base.map(|p| p.join("Better-CUI"))
    })?;
    Some(root.join("keybindings.json"))
}

fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    let meta = match path.symlink_metadata() {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        other => other.context("无法检查设置文件")?,
    };
    // 原子替换会移除链接本身。遇到链接、目录或设备时不把它当成新配置。
    ensure!(meta.is_file(), "设置配置必须是普通文件");
    ensure!(meta.len() <= LIMIT as u64, "设置配置超过 1 MiB");
    let mut bytes = Vec::new();
    // 限制实际读取量，避免文件在检查大小后继续增长。
    File::open(path)?
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= LIMIT, "设置配置超过 1 MiB");
    Ok(Some(bytes))
}

pub(in crate::app) struct Storage {
    path: PathBuf,
    original: Option<Vec<u8>>,
}

impl Storage {
    /// 启动时只读。缺少文件与已有空文件必须分开处理，解析失败由上层提示。
    pub(in crate::app) fn open(path: &Path) -> Result<(Self, Option<Vec<u8>>)> {
        let original = read(path)?;
        Ok((
            Self {
                path: path.to_owned(),
                original: original.clone(),
            },
            original,
        ))
    }

    /// 仅在用户确认修改时调用。写入失败不更新基线，旧配置仍可读取。
    pub(in crate::app) fn write(&mut self, bytes: &[u8]) -> Result<()> {
        ensure!(bytes.len() <= LIMIT, "设置配置超过 1 MiB");
        if self.original.as_deref() == Some(bytes) {
            return self.check_original();
        }
        let parent = self.path.parent().context("设置文件缺少父目录")?;
        fs::create_dir_all(parent).context("无法创建设置目录")?;
        // 锁定独立的空文件。目标文件会被替换，锁在旧文件上无法保护后来的写入者。
        // 保留锁文件名，所有窗口使用同一个系统锁。进程退出或出错时自动释放。
        let stem = self
            .path
            .file_stem()
            .and_then(|s| s.to_str())
            .context("无效设置文件名")?;
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(parent.join(format!(".{stem}.lock")))?;
        lock.try_lock()
            .context("另一窗口正在保存设置，请稍后重试")?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        temp.write_all(bytes)?;
        temp.as_file().sync_all()?;
        // 普通外部编辑器不会参与本程序的锁，尽量靠近替换时刻检查。
        self.check_original()?;
        if self.original.is_none() {
            temp.persist_noclobber(&self.path)
                .context("无法新建设置文件")?;
        } else {
            temp.persist(&self.path).context("无法替换设置文件")?;
        }
        self.original = Some(bytes.to_vec());
        Ok(())
    }

    fn check_original(&self) -> Result<()> {
        ensure!(
            read(&self.path)? == self.original,
            "设置文件已在外部更改，请重新加载后再保存"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_is_read_only_and_saves_update_the_baseline() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("nested/keybindings.json");
        let (mut first, bytes) = Storage::open(&path)?;
        assert!(bytes.is_none() && !path.parent().unwrap().exists());
        let (mut second, _) = Storage::open(&path)?;
        first.write(b"{}")?;
        assert!(second.write(b"[]").is_err());
        first.write(b"{}")?;
        first.write(b"[]")?;
        assert_eq!(Storage::open(&path)?.1.unwrap(), b"[]");
        Ok(())
    }

    #[test]
    fn external_changes_and_deletions_are_preserved() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("keybindings.json");
        fs::write(&path, b"")?;
        let (mut store, bytes) = Storage::open(&path)?;
        assert_eq!(bytes, Some(Vec::new()));
        fs::write(&path, b"external")?;
        assert!(store.write(b"new").is_err());
        assert!(store.write(b"").is_err());
        assert_eq!(fs::read(&path)?, b"external");
        fs::remove_file(&path)?;
        assert!(store.write(b"new").is_err());
        assert!(!path.try_exists()?);
        Ok(())
    }

    #[test]
    fn storage_size_limit_and_lock_are_enforced() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("keybindings.json");
        let (mut store, _) = Storage::open(&path)?;
        let bytes = vec![b' '; LIMIT + 1];
        assert!(store.write(&bytes).is_err());
        assert!(!path.try_exists()?);
        let lock = File::create(dir.path().join(".keybindings.lock"))?;
        lock.try_lock()?;
        assert!(store.write(b"{}").is_err());
        drop(lock);
        store.write(&bytes[..LIMIT])?;
        assert_eq!(Storage::open(&path)?.1.unwrap().len(), LIMIT);
        fs::write(&path, bytes)?;
        assert!(Storage::open(&path).is_err());
        Ok(())
    }
}
