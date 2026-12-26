//! 应用日志：四类（app / launch / server / ai）、脱敏、按大小轮转。
//!
//! 依据：1.3.12bis 第 3 条（日志规范）与 2.5 进程管理第 3 条。
//! - 单文件上限 10MB，滚动删除最旧，保留 10 份（含当前文件）；
//! - 写入前统一脱敏，清单共十二项（登录令牌、正版令牌、API 密钥、UserSig、
//!   房主令牌、完整用户目录路径、RCON 密码、服务端配置里的本机私密 IP、
//!   会话临时密钥、邀请码/恢复码、oneTimeToken、confirmToken），
//!   一律替换为固定占位符，不保留长度、不保留首尾字符。

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, RwLock};

/// 单文件上限：10MB。
pub const LOG_MAX_BYTES: u64 = 10 * 1024 * 1024;
/// 保留份数：10 份（1 份当前 + 9 份轮转备份，见 1.3.12bis 第 3 条）。
pub const LOG_KEEP_FILES: usize = 10;

/// 日志类别（1.3.10：app | launch | server | ai）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogType {
    App,
    Launch,
    Server,
    Ai,
}

impl LogType {
    pub fn as_str(&self) -> &'static str {
        match self {
            LogType::App => "app",
            LogType::Launch => "launch",
            LogType::Server => "server",
            LogType::Ai => "ai",
        }
    }

    fn index(&self) -> usize {
        match self {
            LogType::App => 0,
            LogType::Launch => 1,
            LogType::Server => 2,
            LogType::Ai => 3,
        }
    }
}

/// 单个日志文件的轮转写入器。
///
/// 文件命名：`app.log`（当前）+ `app.log.1` ～ `app.log.9`（越靠后越旧）。
/// 超过 `max_bytes` 时把当前文件转成 `.1`，其余依次后移，最旧一份删除。
pub struct RotatingFile {
    base: PathBuf,
    file: Option<File>,
    max_bytes: u64,
    keep: usize,
}

impl RotatingFile {
    pub fn new(base: PathBuf, max_bytes: u64, keep: usize) -> Self {
        Self {
            base,
            file: None,
            max_bytes,
            keep,
        }
    }

    fn backup_path(&self, idx: usize) -> PathBuf {
        let mut p = self.base.clone().into_os_string();
        p.push(format!(".{}", idx));
        PathBuf::from(p)
    }

    fn ensure_open(&mut self) -> std::io::Result<()> {
        if self.file.is_none() {
            self.file = Some(
                OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&self.base)?,
            );
        }
        Ok(())
    }

    /// 轮转：关闭当前文件，最旧一份（.9）删除，其余依次后移（.8→.9 … .1→.2），当前 → `.1`。
    fn rotate(&mut self) -> std::io::Result<()> {
        self.file.take();
        let oldest = self.backup_path(self.keep - 1);
        let _ = fs::remove_file(&oldest);
        for idx in (1..self.keep - 1).rev() {
            let from = self.backup_path(idx);
            let to = self.backup_path(idx + 1);
            if from.exists() {
                let _ = fs::rename(from, to);
            }
        }
        if self.base.exists() {
            let _ = fs::rename(&self.base, self.backup_path(1));
        }
        Ok(())
    }

    pub fn write_line(&mut self, line: &str) -> std::io::Result<()> {
        self.ensure_open()?;
        if let Ok(meta) = fs::metadata(&self.base) {
            if meta.len() >= self.max_bytes {
                self.rotate()?;
                self.ensure_open()?;
            }
        }
        let f = self.file.as_mut().expect("ensure_open 已打开文件");
        f.write_all(line.as_bytes())?;
        f.flush()
    }

    pub fn flush(&mut self) -> std::io::Result<()> {
        if let Some(f) = self.file.as_mut() {
            f.flush()?;
        }
        Ok(())
    }
}

/// 四类日志的统一入口，带脱敏与轮转。
pub struct Logs {
    dir: PathBuf,
    writers: [Mutex<RotatingFile>; 4],
    secrets: RwLock<Vec<String>>,
    home: String,
}

fn detect_home() -> String {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_default()
}

impl Logs {
    pub fn init(dir: PathBuf) -> std::io::Result<Self> {
        Self::init_with_home(dir, detect_home())
    }

    pub fn init_with_home(dir: PathBuf, home: String) -> std::io::Result<Self> {
        fs::create_dir_all(&dir)?;
        let writers = [
            Mutex::new(RotatingFile::new(dir.join("app.log"), LOG_MAX_BYTES, LOG_KEEP_FILES)),
            Mutex::new(RotatingFile::new(dir.join("launch.log"), LOG_MAX_BYTES, LOG_KEEP_FILES)),
            Mutex::new(RotatingFile::new(dir.join("server.log"), LOG_MAX_BYTES, LOG_KEEP_FILES)),
            Mutex::new(RotatingFile::new(dir.join("ai.log"), LOG_MAX_BYTES, LOG_KEEP_FILES)),
        ];
        Ok(Self {
            dir,
            writers,
            secrets: RwLock::new(Vec::new()),
            home,
        })
    }

    pub fn dir(&self) -> &std::path::Path {
        &self.dir
    }

    /// 登记敏感值（令牌、密钥、邀请码等），写入日志时替换为 `<redacted:token>`。
    pub fn register_secret(&self, secret: impl Into<String>) {
        let s = secret.into();
        if s.len() < 4 {
            return; // 过短的“密钥”没有脱敏价值，且会造成大量误替换
        }
        if let Ok(mut guard) = self.secrets.write() {
            if !guard.contains(&s) {
                guard.push(s);
            }
        }
    }

    /// 写入一行日志（自动加时间戳与类别前缀，自动脱敏）。日志失败不中断业务。
    pub fn write(&self, ty: LogType, line: &str) {
        let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
        let text = format!("{} [{}] {}\n", stamp, ty.as_str(), self.redact(line));
        if let Ok(mut w) = self.writers[ty.index()].lock() {
            let _ = w.write_line(&text);
        }
    }

    pub fn flush_all(&self) {
        for w in &self.writers {
            if let Ok(mut w) = w.lock() {
                let _ = w.flush();
            }
        }
    }

    /// 脱敏（1.3.12bis 第 3 条十二项清单在本阶段的落地）：
    /// 1. 已登记敏感值（令牌/密钥/UserSig/邀请码/恢复码/oneTimeToken/confirmToken 等）→ <redacted:token>
    /// 2. 完整用户目录路径 → <redacted:path>
    /// 3. RCON 密码（rcon.password=...）→ <redacted:rcon>
    /// 4. IPv4 地址（本机私密 IP，含 server-ip 场景）→ <redacted:ip>
    /// 会话临时密钥与房主令牌在产生处即登记为敏感值（见第 1 条），不另行分支。
    pub fn redact(&self, line: &str) -> String {
        let mut out = line.to_string();
        if !self.home.is_empty() {
            out = out.replace(&self.home, "<redacted:path>");
        }
        if let Ok(secrets) = self.secrets.read() {
            for s in secrets.iter() {
                out = out.replace(s.as_str(), "<redacted:token>");
            }
        }
        out = redact_rcon(&out);
        out = redact_ipv4(&out);
        out
    }
}

/// 替换 `rcon.password=` 之后的连续非空白值。
fn redact_rcon(line: &str) -> String {
    const KEY: &str = "rcon.password";
    if !line.contains(KEY) {
        return line.to_string();
    }
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i..].starts_with(&['r', 'c', 'o', 'n', '.', 'p', 'a', 's', 's', 'w', 'o', 'r', 'd'])
        {
            out.push_str(KEY);
            i += KEY.len();
            // 跳过空白与等号
            while i < chars.len() && (chars[i] == ' ' || chars[i] == '\t' || chars[i] == '=') {
                out.push(chars[i]);
                i += 1;
            }
            // 值：连续非空白、非引号、非逗号字符
            let mut has_value = false;
            while i < chars.len()
                && !chars[i].is_whitespace()
                && chars[i] != '"'
                && chars[i] != '\''
                && chars[i] != ','
            {
                has_value = true;
                i += 1;
            }
            if has_value {
                out.push_str("<redacted:rcon>");
            }
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// 替换 IPv4 地址（四段数字）。版本号如 1.20.1 只有三段，不受影响；
/// 形如 21.0.5.11 的四段构建号会被一并替换——按“安全方向宁可多脱”处理。
fn redact_ipv4(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < n {
        let mut j = i;
        let mut matched = true;
        for p in 0..4 {
            let mut v: u32 = 0;
            let mut digits = 0;
            while j < n && chars[j].is_ascii_digit() {
                v = v * 10 + (chars[j] as u32 - '0' as u32);
                digits += 1;
                j += 1;
                if v > 255 {
                    matched = false;
                    break;
                }
            }
            if digits == 0 || v > 255 {
                matched = false;
                break;
            }
            if p < 3 {
                if j < n && chars[j] == '.' {
                    j += 1;
                } else {
                    matched = false;
                    break;
                }
            }
        }
        let boundary_ok = (i == 0 || !chars[i - 1].is_ascii_alphanumeric())
            && (j >= n || !chars[j].is_ascii_alphanumeric());
        if matched && boundary_ok {
            out.push_str("<redacted:ip>");
            i = j;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    #[test]
    fn redacts_registered_secrets() {
        let d = TestDir::new("logs-secret");
        let logs = Logs::init(d.path()).unwrap();
        logs.register_secret("sk-1234567890abcdef");
        let line = logs.redact("请求携带 sk-1234567890abcdef 成功");
        assert!(line.contains("<redacted:token>"));
        assert!(!line.contains("sk-1234567890abcdef"));
    }

    #[test]
    fn redacts_home_path() {
        let d = TestDir::new("logs-home");
        let logs = Logs::init_with_home(d.path(), "/home/tester".to_string()).unwrap();
        let line = logs.redact("读取 /home/tester/.minecraft/versions/1.20.1/x.json 失败");
        assert!(line.contains("<redacted:path>"));
        assert!(!line.contains("/home/tester"));
    }

    #[test]
    fn redacts_rcon_password() {
        let d = TestDir::new("logs-rcon");
        let logs = Logs::init(d.path()).unwrap();
        let line = logs.redact("server.properties: rcon.password=supersecret123");
        assert!(line.contains("rcon.password=<redacted:rcon>"));
        assert!(!line.contains("supersecret123"));
    }

    #[test]
    fn redacts_ipv4_but_not_three_part_versions() {
        let d = TestDir::new("logs-ip");
        let logs = Logs::init(d.path()).unwrap();
        assert!(logs.redact("监听 192.168.1.10:25565").contains("<redacted:ip>"));
        assert!(logs.redact("server-ip=10.0.0.1").contains("<redacted:ip>"));
        // 三段版本号不得被误脱
        assert!(logs.redact("版本 1.20.1 启动").contains("1.20.1"));
    }

    #[test]
    fn writes_timestamped_categorized_lines() {
        let d = TestDir::new("logs-write");
        let logs = Logs::init(d.path()).unwrap();
        logs.write(LogType::App, "hello 启动");
        logs.flush_all();
        let content = fs::read_to_string(d.path().join("app.log")).unwrap();
        assert!(content.contains("[app] hello 启动"));
        // 时间戳形态：YYYY-MM-DD HH:MM:SS.mmm
        let first = content.lines().next().unwrap();
        assert_eq!(first.len() >= 24, true);
        assert!(first[4..5].contains('-') && first[10..11].contains(' '));
    }

    #[test]
    fn rotates_and_keeps_ten_files() {
        let d = TestDir::new("logs-rotate");
        let base = d.path().join("app.log");
        let mut rf = RotatingFile::new(base.clone(), 200, 10);
        for n in 0..60 {
            let line = format!("{:04} {}\n", n, "x".repeat(40));
            rf.write_line(&line).unwrap();
        }
        rf.flush().unwrap();
        // 共 10 份：当前 + .1..9
        let mut files: Vec<PathBuf> = vec![base.clone()];
        for idx in 1..10 {
            files.push(d.path().join(format!("app.log.{}", idx)));
        }
        for f in &files {
            assert!(f.exists(), "缺少文件 {}", f.display());
        }
        assert!(!d.path().join("app.log.10").exists());
        // 每份不超过 max + 一行余量
        for f in &files {
            let size = fs::metadata(f).unwrap().len();
            assert!(size <= 200 + 64, "{} 超限: {size}", f.display());
        }
        // 按 .9→.8→…→.1→当前 顺序拼接后：保留的是最新一段连续行（最旧的被滚动删除）
        let mut numbers = Vec::new();
        let order: Vec<PathBuf> = (1..10).rev().map(|i| d.path().join(format!("app.log.{}", i))).chain([base]).collect();
        for f in order {
            let content = fs::read_to_string(f).unwrap();
            for line in content.lines() {
                let num: u32 = line[..4].parse().unwrap();
                numbers.push(num);
            }
        }
        // 10 份 × 每份约 5 行：保留 40~60 行为合理区间
        assert!(numbers.len() >= 40 && numbers.len() <= 60, "保留行数异常: {}", numbers.len());
        for w in numbers.windows(2) {
            assert_eq!(w[0] + 1, w[1], "行序断裂: {:?}", w);
        }
        // 最新的行（59）必须还在，最旧的行（0）必须已被滚动删除
        assert_eq!(*numbers.last().unwrap(), 59);
        assert!(!numbers.contains(&0));
        assert_eq!(*numbers.first().unwrap(), 60 - numbers.len() as u32);
    }
}
