//! 资源包 / 光影 / 存档 / jar 的本地格式校验与安全解压。
//!
//! 规则来源：1.3.4 resource/download（shader 必须含 shaders/）、resource/import_local（save 探测 level.dat）、
//! 4.5（路径穿越、zip bomb、文件数与总大小限制）、Q27（jar 魔数）。

use crate::error::{ApiError, ErrorCode};
use flate2::read::GzDecoder;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path};

/// 存档 zip 安全上限（4.5：限制文件数与总大小）。
pub const MAX_ZIP_ENTRIES: usize = 20_000;
pub const MAX_ZIP_TOTAL_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const MAX_ZIP_SINGLE_BYTES: u64 = 512 * 1024 * 1024;

/// jar / zip 魔数：PK\x03\x04（普通）、PK\x05\x06（空归档）、PK\x07\x08（分卷）。
pub fn is_zip_magic(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") || bytes.starts_with(b"PK\x07\x08")
}

pub fn check_jar_file(path: &Path) -> Result<(), ApiError> {
    let mut f = File::open(path).map_err(|e| {
        ApiError::new(ErrorCode::InvalidArgument, format!("jar 文件不可读：{e}"))
    })?;
    let mut head = [0u8; 4];
    let n = f.read(&mut head).unwrap_or(0);
    if n < 4 || !is_zip_magic(&head[..n]) {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            "文件不是有效的 jar（缺少 PK 魔数）",
        ));
    }
    let f2 = File::open(path).map_err(|e| {
        ApiError::new(ErrorCode::InvalidArgument, format!("jar 文件不可读：{e}"))
    })?;
    zip::ZipArchive::new(f2).map_err(|_| {
        ApiError::new(ErrorCode::InvalidArgument, "文件不是有效的 jar（zip 结构损坏）")
    })?;
    Ok(())
}

fn open_zip(path: &Path) -> Result<zip::ZipArchive<File>, ApiError> {
    let f = File::open(path).map_err(|e| {
        ApiError::new(ErrorCode::InvalidArgument, format!("压缩包不可读：{e}"))
    })?;
    zip::ZipArchive::new(f).map_err(|_| {
        ApiError::new(ErrorCode::InvalidArgument, "压缩包已损坏或不是 zip 格式")
    })
}

/// 校验 zip 内条目名与属性：拒绝 `..`、绝对路径、盘符、NUL、符号链接。
fn check_entry_safety(name: &str, unix_mode: Option<u32>) -> Result<(), ApiError> {
    if name.is_empty() {
        return Ok(());
    }
    if name.contains('\0') {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            "压缩包内含非法路径（NUL 字符）",
        ));
    }
    if let Some(mode) = unix_mode {
        if mode & 0o170000 == 0o120000 {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("压缩包内含符号链接，已拒绝：{name}"),
            ));
        }
    }
    let normalized = name.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            format!("压缩包内含绝对路径，已拒绝：{name}"),
        ));
    }
    // 盘符（C:）或 UNC 前缀
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            format!("压缩包内含盘符路径，已拒绝：{name}"),
        ));
    }
    for seg in normalized.split('/') {
        if seg == ".." {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("压缩包内含路径穿越（..），已拒绝：{name}"),
            ));
        }
    }
    Ok(())
}

/// 扫描整个 zip 做安全校验（条目数、声明大小、路径、符号链接）。
pub fn validate_zip_safe(path: &Path) -> Result<(), ApiError> {
    let mut zip = open_zip(path)?;
    if zip.len() > MAX_ZIP_ENTRIES {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            format!("压缩包文件数超过上限（{}）", MAX_ZIP_ENTRIES),
        ));
    }
    let mut declared_total: u64 = 0;
    for i in 0..zip.len() {
        let entry = zip.by_index_raw(i).map_err(|_| {
            ApiError::new(ErrorCode::InvalidArgument, "压缩包目录不可读")
        })?;
        check_entry_safety(entry.name(), entry.unix_mode())?;
        let sz = entry.size();
        if sz > MAX_ZIP_SINGLE_BYTES {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("压缩包内单个文件超过上限：{}", entry.name()),
            ));
        }
        declared_total = declared_total.saturating_add(sz);
        if declared_total > MAX_ZIP_TOTAL_BYTES {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "压缩包解压后总大小超过上限（疑似 zip 炸弹）",
            ));
        }
    }
    Ok(())
}

/// 校验并规范化整合包内的相对路径（modrinth.index.json 的 path 与 overrides 相对路径）。
/// 拒绝：空路径、NUL/控制字符、绝对路径、盘符、`..` 穿越；`\` 统一视为路径分隔符。
pub fn safe_rel_path(raw: &str) -> Result<std::path::PathBuf, ApiError> {
    if raw.is_empty() {
        return Err(ApiError::new(ErrorCode::InvalidArgument, "路径为空"));
    }
    if raw.contains('\0') || raw.chars().any(|c| c.is_control()) {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            format!("路径含非法控制字符，已拒绝：{raw}"),
        ));
    }
    let normalized = raw.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            format!("路径为绝对路径，已拒绝：{raw}"),
        ));
    }
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            format!("路径含盘符，已拒绝：{raw}"),
        ));
    }
    let mut out = std::path::PathBuf::new();
    for seg in normalized.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("路径含穿越（..），已拒绝：{raw}"),
            ));
        }
        out.push(seg);
    }
    if out.as_os_str().is_empty() {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            format!("路径无效，已拒绝：{raw}"),
        ));
    }
    Ok(out)
}

/// zip 根目录是否存在指定文件（资源包 pack.mcmeta）。
pub fn zip_has_root_file(path: &Path, file_name: &str) -> Result<bool, ApiError> {
    let mut zip = open_zip(path)?;
    for i in 0..zip.len() {
        let entry = zip.by_index_raw(i).map_err(|_| {
            ApiError::new(ErrorCode::InvalidArgument, "压缩包目录不可读")
        })?;
        if entry.name().replace('\\', "/") == file_name {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 光影包必须存在 shaders/ 目录（任意层级的顶层 shaders/）。
pub fn zip_has_shaders_dir(path: &Path) -> Result<bool, ApiError> {
    let mut zip = open_zip(path)?;
    for i in 0..zip.len() {
        let entry = zip.by_index_raw(i).map_err(|_| {
            ApiError::new(ErrorCode::InvalidArgument, "压缩包目录不可读")
        })?;
        let name = entry.name().replace('\\', "/");
        let trimmed = name.trim_start_matches("./");
        if trimmed == "shaders" || trimmed == "shaders/" || trimmed.starts_with("shaders/") {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 按 1.3.4 (a) 的顺序探测存档 level.dat：根目录 → 唯一一级子目录 → 任意深度唯一一个。
/// 返回 zip 内 level.dat 的条目名；多个或没有时返回 INVALID_ARGUMENT。
pub fn find_save_level_dat(path: &Path) -> Result<String, ApiError> {
    let mut zip = open_zip(path)?;
    let mut root: Option<String> = None;
    let mut first_level: Vec<String> = Vec::new();
    let mut deep: Vec<String> = Vec::new();
    for i in 0..zip.len() {
        let entry = zip.by_index_raw(i).map_err(|_| {
            ApiError::new(ErrorCode::InvalidArgument, "压缩包目录不可读")
        })?;
        let name = entry.name().replace('\\', "/");
        let trimmed = name.trim_start_matches("./").trim_start_matches('/');
        if trimmed == "level.dat" {
            root = Some(trimmed.to_string());
        } else if trimmed.ends_with("/level.dat") {
            let depth = trimmed.matches('/').count();
            if depth == 1 {
                first_level.push(trimmed.to_string());
            } else {
                deep.push(trimmed.to_string());
            }
        }
    }
    if let Some(r) = root {
        return Ok(r);
    }
    if first_level.len() == 1 {
        return Ok(first_level.remove(0));
    }
    if first_level.len() > 1 {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            "压缩包内含多个 level.dat，无法确定世界存档结构",
        ));
    }
    if deep.len() == 1 {
        return Ok(deep.remove(0));
    }
    if deep.len() > 1 {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            "压缩包内含多个 level.dat，无法确定世界存档结构",
        ));
    }
    Err(ApiError::new(
        ErrorCode::InvalidArgument,
        "压缩包内找不到 level.dat，不符合世界存档结构",
    ))
}

/// 从 level.dat 读取世界名（Data.LevelName）与版本号（Data.Version.Name）。
pub fn read_level_info(zip_path: &Path, level_entry: &str) -> Result<(String, String), ApiError> {
    let mut zip = open_zip(zip_path)?;
    let mut entry = zip.by_name(level_entry).map_err(|_| {
        ApiError::new(ErrorCode::InvalidArgument, "压缩包内 level.dat 不可读")
    })?;
    let mut raw = Vec::new();
    entry.read_to_end(&mut raw).map_err(|_| {
        ApiError::new(ErrorCode::InvalidArgument, "level.dat 读取失败")
    })?;
    if raw.len() > 64 * 1024 * 1024 {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            "level.dat 体积异常",
        ));
    }
    let nbt = if raw.starts_with(&[0x1f, 0x8b]) {
        let mut d = GzDecoder::new(&raw[..]);
        let mut out = Vec::new();
        d.read_to_end(&mut out).map_err(|_| {
            ApiError::new(ErrorCode::InvalidArgument, "level.dat 解压失败")
        })?;
        out
    } else {
        raw
    };
    let (level_name, version_name) = parse_level_dat_nbt(&nbt).map_err(|e| {
        ApiError::new(
            ErrorCode::InvalidArgument,
            format!("level.dat 结构不合格：{}", e.message),
        )
    })?;
    let name = level_name.ok_or_else(|| {
        ApiError::new(
            ErrorCode::InvalidArgument,
            "level.dat 缺少 Data.LevelName，无法确定世界目录名",
        )
    })?;
    let clean = sanitize_world_name(&name).ok_or_else(|| {
        ApiError::new(
            ErrorCode::InvalidArgument,
            "level.dat 的 LevelName 含非法字符，无法作为目录名",
        )
    })?;
    Ok((clean, version_name.unwrap_or_default()))
}

/// 世界目录名只保留安全字符；空串或含路径分隔符时返回 None。
pub fn sanitize_world_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 120 {
        return None;
    }
    if trimmed == "." || trimmed == ".." {
        return None;
    }
    if trimmed
        .chars()
        .any(|c| c == '/' || c == '\\' || c == ':' || c == '\0' || c.is_control())
    {
        return None;
    }
    Some(trimmed.to_string())
}

/// 安全解压存档：去掉 level.dat 所在前缀目录，使 level.dat 落在 dest 根。
pub fn extract_save_zip(zip_path: &Path, level_entry: &str, dest: &Path) -> Result<(), ApiError> {
    validate_zip_safe(zip_path)?;
    let prefix = match level_entry.rfind('/') {
        Some(idx) => &level_entry[..=idx],
        None => "",
    };
    if dest.exists() {
        fs::remove_dir_all(dest).map_err(|e| {
            ApiError::new(ErrorCode::DiskFull, format!("清理旧存档目录失败：{e}"))
        })?;
    }
    fs::create_dir_all(dest).map_err(|e| {
        ApiError::new(ErrorCode::DiskFull, format!("创建存档目录失败：{e}"))
    })?;
    let result = (|| -> Result<(), ApiError> {
        let mut zip = open_zip(zip_path)?;
        let mut total_written: u64 = 0;
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).map_err(|_| {
                ApiError::new(ErrorCode::InvalidArgument, "压缩包条目读取失败")
            })?;
            check_entry_safety(entry.name(), entry.unix_mode())?;
            let name = entry.name().replace('\\', "/");
            let name = name.trim_start_matches("./");
            if !prefix.is_empty() {
                if !name.starts_with(prefix) {
                    continue;
                }
            }
            let rel = if prefix.is_empty() { name } else { &name[prefix.len()..] };
            if rel.is_empty() {
                continue;
            }
            let rel_path = Path::new(rel);
            for comp in rel_path.components() {
                if !matches!(comp, Component::Normal(_)) {
                    return Err(ApiError::new(
                        ErrorCode::InvalidArgument,
                        format!("压缩包内含非法路径，已拒绝：{name}"),
                    ));
                }
            }
            let out_path = dest.join(rel_path);
            if entry.is_dir() {
                fs::create_dir_all(&out_path).map_err(|e| {
                    ApiError::new(ErrorCode::DiskFull, format!("创建目录失败：{e}"))
                })?;
                continue;
            }
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent).map_err(|e| {
                    ApiError::new(ErrorCode::DiskFull, format!("创建目录失败：{e}"))
                })?;
            }
            let mut out = File::create(&out_path).map_err(|e| {
                ApiError::new(ErrorCode::DiskFull, format!("写入存档文件失败：{e}"))
            })?;
            let mut buf = [0u8; 64 * 1024];
            loop {
                let n = entry.read(&mut buf).map_err(|_| {
                    ApiError::new(ErrorCode::InvalidArgument, "压缩包内容损坏")
                })?;
                if n == 0 {
                    break;
                }
                total_written = total_written.saturating_add(n as u64);
                if total_written > MAX_ZIP_TOTAL_BYTES {
                    return Err(ApiError::new(
                        ErrorCode::InvalidArgument,
                        "解压后总大小超过上限（疑似 zip 炸弹）",
                    ));
                }
                out.write_all(&buf[..n]).map_err(|e| {
                    ApiError::new(ErrorCode::DiskFull, format!("写入存档文件失败：{e}"))
                })?;
            }
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(dest);
    }
    result
}

// ============================== 最小 NBT 解析（仅 level.dat 的 LevelName / Version.Name） ==============================

struct NbtReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> NbtReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], ApiError> {
        if self.pos + n > self.data.len() {
            return Err(ApiError::new(ErrorCode::InvalidArgument, "NBT 数据截断"));
        }
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, ApiError> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, ApiError> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }
    fn i32(&mut self) -> Result<i32, ApiError> {
        let b = self.take(4)?;
        Ok(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn string(&mut self) -> Result<String, ApiError> {
        let len = self.u16()? as usize;
        let b = self.take(len)?;
        Ok(String::from_utf8_lossy(b).to_string())
    }
    fn skip_payload(&mut self, tag: u8) -> Result<(), ApiError> {
        match tag {
            1 => {
                self.take(1)?;
            }
            2 => {
                self.take(2)?;
            }
            3 => {
                self.take(4)?;
            }
            4 => {
                self.take(8)?;
            }
            5 => {
                self.take(4)?;
            }
            6 => {
                self.take(8)?;
            }
            7 => {
                let len = self.i32()?;
                if len < 0 {
                    return Err(ApiError::new(ErrorCode::InvalidArgument, "NBT 长度非法"));
                }
                self.take(len as usize)?;
            }
            8 => {
                let len = self.u16()? as usize;
                self.take(len)?;
            }
            9 => {
                let elem = self.u8()?;
                let len = self.i32()?;
                if len < 0 || len > 1_000_000 {
                    return Err(ApiError::new(ErrorCode::InvalidArgument, "NBT 列表长度非法"));
                }
                for _ in 0..len {
                    self.skip_payload(elem)?;
                }
            }
            10 => {
                loop {
                    let t = self.u8()?;
                    if t == 0 {
                        break;
                    }
                    let _name = self.string()?;
                    self.skip_payload(t)?;
                }
            }
            11 => {
                let len = self.i32()?;
                if len < 0 {
                    return Err(ApiError::new(ErrorCode::InvalidArgument, "NBT 长度非法"));
                }
                self.take(len as usize * 4)?;
            }
            12 => {
                let len = self.i32()?;
                if len < 0 {
                    return Err(ApiError::new(ErrorCode::InvalidArgument, "NBT 长度非法"));
                }
                self.take(len as usize * 8)?;
            }
            _ => {
                return Err(ApiError::new(
                    ErrorCode::InvalidArgument,
                    format!("NBT 标签类型非法：{tag}"),
                ));
            }
        }
        Ok(())
    }
}

/// 解析 level.dat 根 Compound 下的 Data.LevelName 与 Data.Version.Name。
fn parse_level_dat_nbt(bytes: &[u8]) -> Result<(Option<String>, Option<String>), ApiError> {
    let mut r = NbtReader::new(bytes);
    let root_type = r.u8()?;
    if root_type != 10 {
        return Err(ApiError::new(ErrorCode::InvalidArgument, "level.dat 根标签不是 Compound"));
    }
    let _root_name = r.string()?;
    let mut level_name: Option<String> = None;
    let mut version_name: Option<String> = None;
    loop {
        let tag = r.u8()?;
        if tag == 0 {
            break;
        }
        let name = r.string()?;
        if name == "Data" && tag == 10 {
            loop {
                let t = r.u8()?;
                if t == 0 {
                    break;
                }
                let n = r.string()?;
                match (n.as_str(), t) {
                    ("LevelName", 8) => {
                        level_name = Some(r.string()?);
                    }
                    ("Version", 10) => loop {
                        let vt = r.u8()?;
                        if vt == 0 {
                            break;
                        }
                        let vn = r.string()?;
                        if vn == "Name" && vt == 8 {
                            version_name = Some(r.string()?);
                        } else {
                            r.skip_payload(vt)?;
                        }
                    },
                    _ => r.skip_payload(t)?,
                }
            }
        } else {
            r.skip_payload(tag)?;
        }
    }
    Ok((level_name, version_name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    fn make_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let f = File::create(path).unwrap();
        let mut w = zip::ZipWriter::new(f);
        let opts = SimpleFileOptions::default();
        for (name, data) in entries {
            w.start_file(*name, opts).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap();
    }

    fn nbt_level_dat(level_name: &str, version: &str) -> Vec<u8> {
        // 手工构造最小 NBT：根 Compound { Data: Compound { LevelName: String, Version: Compound { Name: String } } }
        let mut b = Vec::new();
        b.push(10); // root compound
        b.extend_from_slice(&0u16.to_be_bytes());
        b.push(10); // Data
        b.extend_from_slice(&4u16.to_be_bytes());
        b.extend_from_slice(b"Data");
        b.push(8); // LevelName
        b.extend_from_slice(&9u16.to_be_bytes());
        b.extend_from_slice(b"LevelName");
        let ln = level_name.as_bytes();
        b.extend_from_slice(&(ln.len() as u16).to_be_bytes());
        b.extend_from_slice(ln);
        b.push(10); // Version
        b.extend_from_slice(&7u16.to_be_bytes());
        b.extend_from_slice(b"Version");
        b.push(8);
        b.extend_from_slice(&4u16.to_be_bytes());
        b.extend_from_slice(b"Name");
        let vn = version.as_bytes();
        b.extend_from_slice(&(vn.len() as u16).to_be_bytes());
        b.extend_from_slice(vn);
        b.push(0); // end Version
        b.push(0); // end Data
        b.push(0); // end root
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&b).unwrap();
        gz.finish().unwrap()
    }

    #[test]
    fn rejects_traversal_and_symlink_entries() {
        let d = TestDir::new("archive-traversal");
        let z1 = d.path().join("bad1.zip");
        make_zip(&z1, &[("../evil.txt", b"x")]);
        assert_eq!(
            validate_zip_safe(&z1).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
        let z2 = d.path().join("bad2.zip");
        make_zip(&z2, &[("/abs.txt", b"x")]);
        assert_eq!(
            validate_zip_safe(&z2).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
        // 符号链接：unix_mode 0o120777
        let z3 = d.path().join("bad3.zip");
        let f = File::create(&z3).unwrap();
        let mut w = zip::ZipWriter::new(f);
        let opts = SimpleFileOptions::default().unix_permissions(0o120777);
        w.add_symlink("link", "target", opts).unwrap();
        w.finish().unwrap();
        assert_eq!(
            validate_zip_safe(&z3).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn save_zip_level_dat_detection_and_extract() {
        let d = TestDir::new("archive-save");
        let z = d.path().join("world.zip");
        let ld = nbt_level_dat("My World", "1.21.4");
        make_zip(
            &z,
            &[
                ("world/level.dat", &ld),
                ("world/region/r.0.0.mca", b"region"),
            ],
        );
        let entry = find_save_level_dat(&z).unwrap();
        assert_eq!(entry, "world/level.dat");
        let (name, ver) = read_level_info(&z, &entry).unwrap();
        assert_eq!(name, "My World");
        assert_eq!(ver, "1.21.4");
        let dest = d.path().join("saves").join(&name);
        extract_save_zip(&z, &entry, &dest).unwrap();
        assert!(dest.join("level.dat").is_file());
        assert!(dest.join("region").join("r.0.0.mca").is_file());
    }

    #[test]
    fn multiple_level_dat_is_rejected() {
        let d = TestDir::new("archive-multi");
        let z = d.path().join("multi.zip");
        let ld = nbt_level_dat("A", "1.21.4");
        make_zip(&z, &[("a/level.dat", &ld), ("b/level.dat", &ld)]);
        assert_eq!(
            find_save_level_dat(&z).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn jar_magic_rejects_renamed_txt() {
        let d = TestDir::new("archive-jar");
        let p = d.path().join("fake.jar");
        fs::write(&p, b"this is not a jar").unwrap();
        assert_eq!(
            check_jar_file(&p).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
    }
}
