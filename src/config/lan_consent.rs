//! 非回环监听确认独立于可导入的配置。除同范围比较外，只能在控制线程调用。
use std::{
    fs,
    io::{self, Read},
    os::windows::ffi::OsStrExt,
    path::Path,
};

use serde::Serialize;
use sha2::{Digest, Sha256};

use super::{Config, ConfigError, persistence, secrets};

pub(crate) const FILE_NAME: &str = "lan-consent.dat";
const MAGIC: &[u8] = b"AI Relay manual LAN consent\0\x01";
const MAX_BYTES: u64 = 64 * 1024;

// 界面、日志、历史保留策略及 Windows 登录偏好不会改变对外提供的代理能力。
fn scope(config: &Config) -> impl Serialize + PartialEq + '_ {
    (
        config.schema_version,
        &config.listen,
        &config.upstream,
        &config.keys,
        &config.access,
        &config.proxy,
        &config.cors,
        &config.network,
        &config.storage,
    )
}

pub(crate) fn same_scope(saved: &Config, draft: &Config) -> bool {
    scope(saved) == scope(draft)
}

fn io_error(error: io::Error) -> ConfigError {
    ConfigError::Io {
        operation: "LAN consent",
        kind: error.kind(),
    }
}

fn fingerprint(directory: &Path, config: &Config) -> Result<[u8; 32], ConfigError> {
    if !directory.is_absolute() {
        return Err(ConfigError::AbsolutePathRequired);
    }
    let directory = directory.canonicalize().map_err(io_error)?;
    let mut hash = Sha256::new();
    for unit in directory.as_os_str().encode_wide().chain(Some(0)) {
        hash.update(unit.to_le_bytes());
    }
    // 凭据参与范围比较，直接送入摘要，不构造或写入含凭据的 JSON 副本。
    serde_json::to_writer(&mut hash, &scope(config)).map_err(|_| ConfigError::Serialization)?;
    Ok(hash.finalize().into())
}

// 缺失与无法识别必须区分：后者不能当作本应用可覆盖、删除的偏好。
fn load(directory: &Path) -> Result<Option<[u8; 32]>, ConfigError> {
    if !directory.is_absolute() {
        return Err(ConfigError::AbsolutePathRequired);
    }
    let path = directory.join(FILE_NAME);
    if !persistence::regular_file(&path)? {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(MAX_BYTES + 1).read_to_end(&mut bytes))
        .map_err(io_error)?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_BYTES {
        return Err(io_error(io::ErrorKind::InvalidData.into()));
    }
    let record = secrets::unprotect(&bytes)?;
    record
        .strip_prefix(MAGIC)
        .and_then(|digest| digest.try_into().ok())
        .map(Some)
        .ok_or_else(|| io_error(io::ErrorKind::InvalidData.into()))
}

pub(crate) fn remembered(directory: &Path, config: &Config) -> bool {
    !config.listen.address.is_loopback()
        && matches!(load(directory), Ok(Some(digest)) if fingerprint(directory, config) == Ok(digest))
}

pub(crate) fn remember(directory: &Path, config: &Config) -> Result<(), ConfigError> {
    let existing = load(directory)?.is_some();
    let digest = fingerprint(directory, config)?;
    let protected = secrets::protect(&[MAGIC, &digest].concat())?;
    persistence::save_preference(&directory.join(FILE_NAME), &protected, existing)
}

/// 主文件已提交。只处理能证明属于原范围或新范围的旧确认，不能误删其他数据。
pub(crate) fn invalidate(
    directory: &Path,
    previous: Option<&Config>,
    next: &Config,
) -> Result<(), ConfigError> {
    let mut candidates = previous
        .into_iter()
        .chain([next])
        .filter(|c| !c.listen.address.is_loopback())
        .peekable();
    if candidates.peek().is_none() {
        return Ok(());
    }
    if let Some(stored) = load(directory)? {
        for candidate in candidates {
            if stored == fingerprint(directory, candidate)? {
                return forget(directory, candidate);
            }
        }
    }
    Ok(())
}

pub(crate) fn forget(directory: &Path, config: &Config) -> Result<(), ConfigError> {
    if let Some(stored) = load(directory)? {
        if stored != fingerprint(directory, config)? {
            return Err(ConfigError::ExternalModification);
        }
        fs::remove_file(directory.join(FILE_NAME)).map_err(io_error)?;
    }
    Ok(())
}
