//! 下载引擎（4.7.2 / 4.7.6 / CONTRACT 第 5 节七条硬规则）。
//!
//! 七条硬规则落点：
//! 1. 候选有序列表：[首选源 → 官方源 → 其它已配置源]，官方源恒在候选内兜底；
//! 2. 独立超时预算：镜像 10s / 社区 20s / 官方 30s；连接失败 / 429 / 5xx / 超时立即换下一候选；
//!    404 判该候选失败且不重试；
//! 3. 禁源条件表：404 / 502 / 数据异常 / 合并失败禁源；403 / 429 对镜像不禁、对官方禁；
//!    磁盘空间不足直接整体失败、不换源；
//! 4. 断点续传：Range 续传 + 进度回调 + 可暂停；速度低于 256KB/s 即断链并从 Range 续、不从头下；
//!    单文件 60 秒无进展判死（实现自定，文档未覆盖）；
//! 5. 降级不丢弃：416 或 ContentLength 与预期不符 → 该源挪进单线程可用池，仅对该文件降级单线程，
//!    不计失败、不禁源；全候选失败后关闭多线程、单线程整文件重试一轮，再判失败；
//! 6. 哈希强制校验：缺哈希拒绝并报 HASH_MISMATCH；单文件校验失败重试 1 次，仍失败中止任务；
//! 7. 并发上限默认 8（测试降为 4）；拒绝 file://、私有网段、回环地址（白名单镜像除外）；
//!    重定向上限 5 跳（ureq 默认）。

use crate::error::{ApiError, ErrorCode};
use crate::task::{Phase, TaskCtl};
use sha2::{Digest, Sha256, Sha512};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const DEFAULT_CONCURRENCY: usize = 8;
/// 测试环境并发降为 4（资源约束）。
pub const TEST_CONCURRENCY: usize = 4;
pub const MIRROR_TIMEOUT: Duration = Duration::from_secs(10);
pub const COMMUNITY_TIMEOUT: Duration = Duration::from_secs(20);
pub const OFFICIAL_TIMEOUT: Duration = Duration::from_secs(30);
/// 速度下限 256KB/s：低于即断链并从 Range 续传（4.7.6(c)）。
pub const SPEED_FLOOR_BYTES_PER_SEC: u64 = 256 * 1024;
/// 单文件 60 秒无进展判死（实现自定，文档未覆盖）。
pub const STALL_DEADLINE: Duration = Duration::from_secs(60);
/// 多线程切分阈值：小于该体积的文件走单线程（减少无意义的分片请求）。
const MT_MIN_SIZE: u64 = 512 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
// 重定向上限 5 跳：ureq 默认即 5，无需额外配置（规则 7）。

/// 系统代理（HTTP_PROXY / HTTPS_PROXY），本机与 NO_PROXY 命中的主机不走代理。
pub(crate) fn proxy_for_url(url: &str) -> Option<ureq::Proxy> {
    let lower = url.to_ascii_lowercase();
    let rest = lower.split_once("://").map(|(_, r)| r)?;
    let host_port = rest.split('/').next().unwrap_or_default();
    let host = if host_port.starts_with('[') {
        host_port.split(']').next().unwrap_or_default().trim_start_matches('[')
    } else {
        host_port.split(':').next().unwrap_or_default()
    };
    if host == "localhost" || host == "127.0.0.1" || host == "::1" || host == "0.0.0.0" {
        return None;
    }
    if let Ok(no_proxy) = std::env::var("NO_PROXY").or_else(|_| std::env::var("no_proxy")) {
        for entry in no_proxy.split(',') {
            let e = entry.trim().trim_start_matches('.').to_ascii_lowercase();
            if !e.is_empty() && (host == e || host.ends_with(&format!(".{e}"))) {
                return None;
            }
        }
    }
    let raw = std::env::var("HTTPS_PROXY")
        .or_else(|_| std::env::var("https_proxy"))
        .or_else(|_| std::env::var("HTTP_PROXY"))
        .or_else(|_| std::env::var("http_proxy"))
        .ok()?;
    if raw.trim().is_empty() {
        return None;
    }
    ureq::Proxy::new(&raw).ok()
}

/// 构造带超时预算与系统代理的 ureq Agent。
pub(crate) fn agent_for(
    url: &str,
    connect: Duration,
    total: Option<Duration>,
    read: Option<Duration>,
) -> ureq::Agent {
    let mut b = ureq::AgentBuilder::new()
        .timeout_connect(connect)
        .user_agent(USER_AGENT);
    if let Some(t) = total {
        b = b.timeout(t);
    }
    if let Some(r) = read {
        b = b.timeout_read(r);
    }
    if let Some(p) = proxy_for_url(url) {
        b = b.proxy(p);
    }
    b.build()
}

/// 下载源类型（决定超时预算与 403/429 禁源口径）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Official,
    Mirror,
    Community,
}

impl SourceKind {
    fn timeout(&self) -> Duration {
        match self {
            SourceKind::Official => OFFICIAL_TIMEOUT,
            SourceKind::Mirror => MIRROR_TIMEOUT,
            SourceKind::Community => COMMUNITY_TIMEOUT,
        }
    }
    fn is_official(&self) -> bool {
        matches!(self, SourceKind::Official)
    }
}

/// 一个下载源配置。`replaces` 为可被该源前缀替换的官方前缀列表（2.2 第 2 条）。
#[derive(Debug, Clone)]
pub struct DownloadSource {
    pub id: String,
    pub kind: SourceKind,
    pub base_url: String,
    pub replaces: Vec<String>,
}

impl DownloadSource {
    pub fn official() -> Self {
        Self {
            id: "official".to_string(),
            kind: SourceKind::Official,
            base_url: String::new(),
            replaces: Vec::new(),
        }
    }
}

/// 期望哈希（A 档强制校验；sha1 与 sha256 二选一或都给）。
#[derive(Debug, Clone)]
pub struct ExpectedHash {
    pub alg: HashAlg,
    pub hex: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HashAlg {
    Sha1,
    Sha256,
    Sha512,
}

/// 调用层有限重试：只对瞬时网络类错误（NETWORK_TIMEOUT / RATE_LIMITED）整轮重来，
/// 不改变第 5 节的候选顺序、超时预算与禁源口径；每次重试前短暂退避并响应取消/暂停。
/// 404 判定的 DOWNLOAD_FAILED 与 HASH_MISMATCH 不重试（引擎内已按规则处理）。
pub fn retry_transient<T>(
    ctl: &TaskCtl,
    max_retries: u32,
    mut op: impl FnMut() -> Result<T, ApiError>,
) -> Result<T, ApiError> {
    let mut attempt = 0u32;
    loop {
        match op() {
            Ok(v) => return Ok(v),
            Err(e) => {
                let transient = matches!(
                    e.code,
                    ErrorCode::NetworkTimeout | ErrorCode::RateLimited
                );
                if !transient || attempt >= max_retries {
                    return Err(e);
                }
                attempt += 1;
                for _ in 0..attempt {
                    ctl.checkpoint()?;
                    std::thread::sleep(Duration::from_millis(150));
                }
            }
        }
    }
}

/// 单个候选 URL。
#[derive(Debug, Clone)]
pub struct Candidate {
    pub source_id: String,
    pub kind: SourceKind,
    pub url: String,
}

/// 下载引擎：候选构造、禁源表、Range 续传、多线程分片、哈希校验。
#[derive(Clone)]
pub struct DownloadEngine {
    sources: Vec<DownloadSource>,
    concurrency: usize,
    whitelist: Vec<String>,
    banned: Arc<Mutex<HashSet<String>>>,
    mt_min_size: u64,
}

impl DownloadEngine {
    /// 生产默认：仅官方源、并发 8、无回环/内网白名单。
    pub fn official_only(concurrency: usize) -> Self {
        Self::new(vec![DownloadSource::official()], concurrency, Vec::new())
    }

    pub fn new(sources: Vec<DownloadSource>, concurrency: usize, whitelist: Vec<String>) -> Self {
        let mut sources = sources;
        if !sources.iter().any(|s| s.kind.is_official()) {
            sources.push(DownloadSource::official());
        }
        Self {
            sources,
            concurrency: concurrency.max(1),
            whitelist,
            banned: Arc::new(Mutex::new(HashSet::new())),
            mt_min_size: MT_MIN_SIZE,
        }
    }

    /// 测试辅助：把本机回环地址加入白名单（规则 7 的显式白名单例外）。
    pub fn allow_host(mut self, host: &str) -> Self {
        self.whitelist.push(host.to_string());
        self
    }

    /// 测试辅助：降低多线程切分阈值（仍保持真实的 Range/分片逻辑）。
    #[cfg(test)]
    pub fn with_mt_min_size(mut self, size: u64) -> Self {
        self.mt_min_size = size;
        self
    }

    pub fn concurrency(&self) -> usize {
        self.concurrency
    }

    pub fn is_banned(&self, source_id: &str) -> bool {
        self.banned
            .lock()
            .map(|g| g.contains(source_id))
            .unwrap_or(false)
    }

    fn ban(&self, source_id: &str) {
        if let Ok(mut g) = self.banned.lock() {
            g.insert(source_id.to_string());
        }
    }

    /// 构造某官方 URL 的有序候选列表（规则 1）。
    pub fn candidates(&self, url: &str) -> Vec<Candidate> {
        let mut out: Vec<Candidate> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for src in &self.sources {
            let mapped = if src.kind.is_official() {
                url.to_string()
            } else {
                match src.replaces.iter().find(|p| url.starts_with(p.as_str())) {
                    Some(prefix) => url.replacen(prefix, &src.base_url, 1),
                    None => continue, // 未匹配到替换规则：该源不参与本 URL
                }
            };
            if seen.insert(mapped.clone()) {
                out.push(Candidate {
                    source_id: src.id.clone(),
                    kind: src.kind,
                    url: mapped,
                });
            }
        }
        // 官方源恒在候选内兜底。
        if seen.insert(url.to_string()) {
            out.push(Candidate {
                source_id: "official".to_string(),
                kind: SourceKind::Official,
                url: url.to_string(),
            });
        }
        out
    }

    /// 规则 7：拒绝 file:// 协议、私有网段、回环地址（显式白名单除外）。
    pub fn url_allowed(&self, url: &str) -> Result<(), ApiError> {
        let lower = url.to_ascii_lowercase();
        if !(lower.starts_with("http://") || lower.starts_with("https://")) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "下载地址协议非法（仅允许 http/https）",
            ));
        }
        let rest = lower
            .split_once("://")
            .map(|(_, r)| r)
            .unwrap_or_default();
        let host_port = rest.split('/').next().unwrap_or_default();
        let host = if host_port.starts_with('[') {
            host_port.split(']').next().unwrap_or_default().trim_start_matches('[')
        } else {
            host_port.split(':').next().unwrap_or_default()
        };
        let is_local = host == "localhost"
            || host == "::1"
            || host.starts_with("127.")
            || host.starts_with("10.")
            || host.starts_with("192.168.")
            || is_private_172(host)
            || host.starts_with("169.254.")
            || host.starts_with("0.");
        if is_local && !self.whitelist.iter().any(|w| w == host) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "下载地址指向本机或私有网段，且未加入白名单",
            ));
        }
        Ok(())
    }
}

fn is_private_172(host: &str) -> bool {
    if let Some(rest) = host.strip_prefix("172.") {
        if let Some(second) = rest.split('.').next().and_then(|s| s.parse::<u8>().ok()) {
            return (16..=31).contains(&second);
        }
    }
    false
}

/// 对 HTTP 状态码分类（规则 2/3）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusClass {
    /// 连接失败 / 5xx（非 502）/ 超时 / 429 / 403：立即换下一候选，不禁源（官方 403/429 除外）。
    NextNoBan,
    /// 立即换下一候选并禁源（404 / 502 / 403·429 官方）。
    NextBan,
    /// 416 / ContentLength 不符：降级单线程，不计失败、不禁源。
    RangeNotSupported,
}

pub fn classify_status(status: u16, kind: SourceKind) -> StatusClass {
    match status {
        404 | 502 => StatusClass::NextBan,
        403 | 429 => {
            if kind.is_official() {
                StatusClass::NextBan
            } else {
                StatusClass::NextNoBan
            }
        }
        416 => StatusClass::RangeNotSupported,
        _ => StatusClass::NextNoBan,
    }
}

/// 哈希计算（流式读文件）。
pub fn hash_file(path: &Path, alg: HashAlg) -> std::io::Result<String> {
    let mut f = File::open(path)?;
    let mut buf = [0u8; 64 * 1024];
    match alg {
        HashAlg::Sha1 => {
            let mut h = Sha1Compat::new();
            loop {
                let n = f.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                h.update(&buf[..n]);
            }
            Ok(h.hex())
        }
        HashAlg::Sha256 => {
            let mut h = Sha256::new();
            loop {
                let n = f.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                h.update(&buf[..n]);
            }
            Ok(h.finalize().iter().map(|b| format!("{:02x}", b)).collect())
        }
        HashAlg::Sha512 => {
            let mut h = Sha512::new();
            loop {
                let n = f.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                h.update(&buf[..n]);
            }
            Ok(h.finalize().iter().map(|b| format!("{:02x}", b)).collect())
        }
    }
}

/// 轻量 SHA1 实现（避免为单一算法再引依赖；仅用于校验，不用于安全场景）。
pub struct Sha1Compat {
    h: [u32; 5],
    buf: Vec<u8>,
    len: u64,
}

impl Sha1Compat {
    pub fn new() -> Self {
        Self {
            h: [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0],
            buf: Vec::new(),
            len: 0,
        }
    }
    pub fn update(&mut self, data: &[u8]) {
        self.len += data.len() as u64;
        self.buf.extend_from_slice(data);
        while self.buf.len() >= 64 {
            let block: Vec<u8> = self.buf.drain(..64).collect();
            self.process(&block);
        }
    }
    pub fn hex(mut self) -> String {
        let bit_len = self.len * 8;
        self.buf.push(0x80);
        while self.buf.len() % 64 != 56 {
            self.buf.push(0);
        }
        self.buf.extend_from_slice(&bit_len.to_be_bytes());
        let blocks: Vec<Vec<u8>> = self.buf.chunks(64).map(|c| c.to_vec()).collect();
        for b in blocks {
            self.process(&b);
        }
        self.h.iter().map(|w| format!("{:08x}", w)).collect()
    }
    fn process(&mut self, block: &[u8]) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) =
            (self.h[0], self.h[1], self.h[2], self.h[3], self.h[4]);
        for i in 0..80 {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(w[i]);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        self.h[0] = self.h[0].wrapping_add(a);
        self.h[1] = self.h[1].wrapping_add(b);
        self.h[2] = self.h[2].wrapping_add(c);
        self.h[3] = self.h[3].wrapping_add(d);
        self.h[4] = self.h[4].wrapping_add(e);
    }
}

impl Default for Sha1Compat {
    fn default() -> Self {
        Self::new()
    }
}

const USER_AGENT: &str = "Mozilla/5.0 LauncherDev/1.0";
/// 速度窗口：2 秒内平均低于 256KB/s 即判慢（规则 4）。
const SPEED_WINDOW: Duration = Duration::from_secs(2);

/// 单次候选尝试的失败分类（内部流转用）。
#[derive(Debug, Clone)]
enum AttemptFail {
    Cancelled(ApiError),
    Disk(ApiError),
    /// 416 / 服务端忽略 Range / ContentLength 不符：降级单线程，不计失败、不禁源。
    RangeNotSupported,
    /// 连接失败 / 超时 / 60 秒无进展 / 提前断流。
    Network,
    /// HTTP 状态失败（是否禁源已在 classify_http 里处理）。
    Http(u16),
}

fn disk_err(e: std::io::Error) -> AttemptFail {
    AttemptFail::Disk(ApiError::new(ErrorCode::DiskFull, format!("写盘失败：{e}")))
}

/// 单次候选尝试的记录（写入 error.detail：试过哪些源、每个源什么错、耗时多少）。
#[derive(Debug, Clone)]
struct AttemptRecord {
    source_id: String,
    kind: SourceKind,
    host: String,
    reason: String,
    elapsed_ms: u128,
}

fn kind_label(kind: SourceKind) -> &'static str {
    match kind {
        SourceKind::Official => "官方源",
        SourceKind::Mirror => "镜像源",
        SourceKind::Community => "社区 API",
    }
}

/// 从 URL 提取主机名（detail 只写主机，不写完整路径与查询串，避免泄漏令牌）。
pub(crate) fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    rest.split('/').next().unwrap_or(rest).to_string()
}

fn fail_reason(f: &AttemptFail) -> String {
    match f {
        AttemptFail::Cancelled(_) => "已取消".to_string(),
        AttemptFail::Disk(_) => "磁盘写入失败".to_string(),
        AttemptFail::RangeNotSupported => "Range 不支持或内容长度不符（已降级单线程）".to_string(),
        AttemptFail::Network => "连接失败或超时".to_string(),
        AttemptFail::Http(404) => "HTTP 404（清单路径错）".to_string(),
        AttemptFail::Http(429) => "HTTP 429（限流）".to_string(),
        AttemptFail::Http(502) => "HTTP 502（源站故障）".to_string(),
        AttemptFail::Http(code) => format!("HTTP {code}"),
    }
}

fn make_record(cand: &Candidate, f: &AttemptFail, elapsed: Duration) -> AttemptRecord {
    AttemptRecord {
        source_id: cand.source_id.clone(),
        kind: cand.kind,
        host: host_of(&cand.url),
        reason: fail_reason(f),
        elapsed_ms: elapsed.as_millis(),
    }
}

fn format_detail(records: &[AttemptRecord]) -> String {
    records
        .iter()
        .map(|r| {
            format!(
                "{} {}（{}）：{}，耗时 {:.1}s",
                kind_label(r.kind),
                r.source_id,
                r.host,
                r.reason,
                r.elapsed_ms as f64 / 1000.0
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn final_error(fails: &[AttemptFail], records: &[AttemptRecord], what: &str) -> ApiError {
    let has_429 = fails.iter().any(|f| matches!(f, AttemptFail::Http(429)));
    let all_network = !fails.is_empty()
        && fails
            .iter()
            .all(|f| matches!(f, AttemptFail::Network | AttemptFail::RangeNotSupported));
    let err = if has_429 {
        ApiError::new(ErrorCode::RateLimited, format!("{what}失败：下载源限流（429）"))
    } else if all_network {
        ApiError::new(
            ErrorCode::NetworkTimeout,
            format!("{what}失败：网络不可用或连接超时（已尝试全部候选）"),
        )
    } else {
        ApiError::new(
            ErrorCode::DownloadFailed,
            format!("{what}失败：已尝试全部候选仍无法完成"),
        )
    };
    let detail = format_detail(records);
    if detail.is_empty() {
        err
    } else {
        err.with_detail(detail)
    }
}

/// 断点续传用的分片/临时文件路径（<dest>.part 或 <dest>.brpart<i>）。
fn part_path(dest: &Path) -> PathBuf {
    let mut os = dest.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}

fn chunk_path(dest: &Path, idx: usize) -> PathBuf {
    let mut os = dest.as_os_str().to_os_string();
    os.push(format!(".brpart{idx}"));
    PathBuf::from(os)
}

fn verify_hashes(path: &Path, hashes: &[ExpectedHash]) -> bool {
    for h in hashes {
        match hash_file(path, h.alg) {
            Ok(actual) => {
                if !actual.eq_ignore_ascii_case(h.hex.trim()) {
                    return false;
                }
            }
            Err(_) => return false,
        }
    }
    true
}

struct PumpOutcome {
    eof: bool,
}

/// 读响应体写入 writer：
/// - 每 2 秒窗口检查速度下限 256KB/s，低于则断链（eof=false），由调用方从 Range 续传；
/// - 60 秒无任何数据判死（Network）；
/// - 取消 / 磁盘错误原样抛出。
fn pump_stream(
    reader: &mut dyn Read,
    writer: &mut File,
    ctl: &TaskCtl,
    total: u64,
    shared_done: Option<&AtomicU64>,
    max_bytes: u64,
) -> Result<PumpOutcome, AttemptFail> {
    let mut buf = [0u8; 64 * 1024];
    let mut written: u64 = 0;
    let mut window_start = Instant::now();
    let mut window_bytes: u64 = 0;
    let mut last_data = Instant::now();
    loop {
        if written >= max_bytes {
            return Ok(PumpOutcome { eof: true });
        }
        ctl.checkpoint().map_err(AttemptFail::Cancelled)?;
        if last_data.elapsed() > STALL_DEADLINE {
            return Err(AttemptFail::Network); // 60 秒无进展判死（实现自定）
        }
        let to_read = (max_bytes - written).min(buf.len() as u64) as usize;
        match reader.read(&mut buf[..to_read]) {
            Ok(0) => return Ok(PumpOutcome { eof: true }),
            Ok(n) => {
                writer.write_all(&buf[..n]).map_err(disk_err)?;
                written += n as u64;
                window_bytes += n as u64;
                last_data = Instant::now();
                let done_now = match shared_done {
                    Some(c) => c.fetch_add(n as u64, Ordering::SeqCst) + n as u64,
                    None => written,
                };
                ctl.progress(Phase::Download, done_now, total.max(done_now), 0);
                if window_start.elapsed() >= SPEED_WINDOW {
                    let secs = window_start.elapsed().as_secs_f64().max(0.001);
                    let rate = (window_bytes as f64 / secs) as u64;
                    if rate < SPEED_FLOOR_BYTES_PER_SEC {
                        // 低于速度下限：断链，调用方从 Range 续传（不从头下）
                        return Ok(PumpOutcome { eof: false });
                    }
                    window_start = Instant::now();
                    window_bytes = 0;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(AttemptFail::Network),
        }
    }
}

impl DownloadEngine {
    /// 拉取小体量元数据（版本 JSON / assetIndex 等）：逐候选尝试，按候选类型独立超时。
    pub fn fetch_bytes(&self, url: &str, ctl: &TaskCtl) -> Result<Vec<u8>, ApiError> {
        self.url_allowed(url)?;
        let candidates = self.candidates(url);
        let mut fails: Vec<AttemptFail> = Vec::new();
        let mut records: Vec<AttemptRecord> = Vec::new();
        for cand in &candidates {
            if self.is_banned(&cand.source_id) {
                continue;
            }
            ctl.checkpoint()?;
            let t0 = Instant::now();
            match self.fetch_one(cand, ctl) {
                Ok(bytes) => return Ok(bytes),
                Err(AttemptFail::Cancelled(e)) | Err(AttemptFail::Disk(e)) => return Err(e),
                Err(f) => {
                    records.push(make_record(cand, &f, t0.elapsed()));
                    fails.push(f);
                }
            }
        }
        Err(final_error(&fails, &records, "元数据"))
    }

    fn fetch_one(&self, cand: &Candidate, ctl: &TaskCtl) -> Result<Vec<u8>, AttemptFail> {
        let agent = agent_for(&cand.url, CONNECT_TIMEOUT, Some(cand.kind.timeout()), None);
        let resp = match agent.get(&cand.url).call() {
            Ok(r) => r,
            Err(ureq::Error::Status(code, _)) => return Err(self.classify_http(cand, code)),
            Err(_) => return Err(AttemptFail::Network),
        };
        let mut reader = resp.into_reader();
        let mut out = Vec::new();
        let mut buf = [0u8; 32 * 1024];
        loop {
            ctl.checkpoint().map_err(AttemptFail::Cancelled)?;
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => out.extend_from_slice(&buf[..n]),
                Err(_) => return Err(AttemptFail::Network),
            }
        }
        Ok(out)
    }

    /// HTTP 状态分类 + 禁源落表（规则 2/3）。
    fn classify_http(&self, cand: &Candidate, status: u16) -> AttemptFail {
        match classify_status(status, cand.kind) {
            StatusClass::NextBan => {
                self.ban(&cand.source_id);
                AttemptFail::Http(status)
            }
            StatusClass::NextNoBan => AttemptFail::Http(status),
            StatusClass::RangeNotSupported => AttemptFail::RangeNotSupported,
        }
    }

    /// 下载单个文件并强制校验哈希（规则 4/5/6）。
    ///
    /// - dest 已存在且哈希一致 → 直接跳过，不重复下载；
    /// - 哈希不符 → 删除后重试 1 次，仍不符报 HASH_MISMATCH 中止任务；
    /// - 无任何可用哈希 → 拒绝下载并报 HASH_MISMATCH（规则 6）。
    pub fn download_file(
        &self,
        url: &str,
        dest: &Path,
        hashes: &[ExpectedHash],
        size: Option<u64>,
        ctl: &TaskCtl,
    ) -> Result<(), ApiError> {
        if hashes.is_empty() {
            return Err(ApiError::new(
                ErrorCode::HashMismatch,
                "源方未提供任何可用哈希，拒绝下载",
            )
            .with_detail(format!("{}：清单未提供 sha1/sha256，拒绝放行", host_of(url))));
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                ApiError::new(ErrorCode::DiskFull, format!("创建下载目录失败：{e}"))
            })?;
        }
        if dest.is_file() && verify_hashes(dest, hashes) {
            let _ = fs::remove_file(part_path(dest));
            return Ok(());
        }
        self.url_allowed(url)?;
        let started = Instant::now();
        let mut ok = false;
        for attempt in 0..2 {
            ctl.checkpoint()?;
            let _ = fs::remove_file(dest);
            self.transfer(url, dest, size, ctl)?;
            if verify_hashes(dest, hashes) {
                ok = true;
                break;
            }
            let _ = fs::remove_file(dest);
            if attempt == 0 {
                continue; // 单文件校验失败重试 1 次（规则 6）
            }
        }
        if ok {
            // 重试路径可能残留上一次单线程尝试的 .part（多线程合并路径不碰它）
            let _ = fs::remove_file(part_path(dest));
            Ok(())
        } else {
            Err(ApiError::new(
                ErrorCode::HashMismatch,
                "下载产物哈希校验失败（已重试 1 次）",
            )
            .with_detail(format!(
                "官方源（{}）：下载完成但哈希校验失败（已重试 1 次），耗时 {:.1}s",
                host_of(url),
                started.elapsed().as_secs_f64()
            )))
        }
    }

    /// B 档无哈希下载（4.6 规则 5：源方给就校验，不给就如实标注不假装校验过）。
    /// 仅用于 OptiFine 这类官网明确不给哈希的来源，调用方负责在日志里写“无哈希可校验”。
    pub fn download_unverified(
        &self,
        url: &str,
        dest: &Path,
        size: Option<u64>,
        ctl: &TaskCtl,
    ) -> Result<(), ApiError> {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                ApiError::new(ErrorCode::DiskFull, format!("创建下载目录失败：{e}"))
            })?;
        }
        self.url_allowed(url)?;
        let _ = fs::remove_file(dest);
        self.transfer(url, dest, size, ctl)?;
        let _ = fs::remove_file(part_path(dest));
        Ok(())
    }

    /// 候选循环：多线程尝试 → 单线程整文件重试一轮（规则 1/2/5）。
    fn transfer(
        &self,
        url: &str,
        dest: &Path,
        size: Option<u64>,
        ctl: &TaskCtl,
    ) -> Result<(), ApiError> {
        let candidates = self.candidates(url);
        let mut fails: Vec<AttemptFail> = Vec::new();
        let mut records: Vec<AttemptRecord> = Vec::new();
        let mut single_pool: Vec<Candidate> = Vec::new();
        let mut mt_pool: Vec<Candidate> = Vec::new();
        for cand in &candidates {
            if self.is_banned(&cand.source_id) {
                continue;
            }
            self.url_allowed(&cand.url)?;
            mt_pool.push(cand.clone());
        }

        // 阶段 A：多线程尝试（大小已知且达到阈值才分片）
        let can_mt = matches!(size, Some(s) if s >= self.mt_min_size);
        if can_mt {
            for cand in &mt_pool {
                if self.is_banned(&cand.source_id) {
                    continue;
                }
                ctl.checkpoint()?;
                let t0 = Instant::now();
                match self.try_multithread(cand, dest, size.unwrap_or(0), ctl) {
                    Ok(()) => return Ok(()),
                    Err(AttemptFail::RangeNotSupported) => {
                        // 416 / Range 不支持：该源降级单线程，不计失败、不禁源（规则 5）
                        single_pool.push(cand.clone());
                    }
                    Err(AttemptFail::Cancelled(e)) | Err(AttemptFail::Disk(e)) => return Err(e),
                    Err(f) => {
                        records.push(make_record(cand, &f, t0.elapsed()));
                        fails.push(f);
                    }
                }
            }
        } else {
            single_pool = mt_pool.clone();
        }

        // 阶段 B：关闭多线程、单线程整文件重试一轮（含降级源与先前失败的候选）
        let mut tried: HashSet<String> = HashSet::new();
        for cand in single_pool.iter().chain(mt_pool.iter()) {
            if !tried.insert(cand.url.clone()) {
                continue;
            }
            if self.is_banned(&cand.source_id) {
                continue;
            }
            ctl.checkpoint()?;
            let t0 = Instant::now();
            match self.try_single(cand, dest, size, true, ctl) {
                Ok(()) => return Ok(()),
                Err(AttemptFail::Cancelled(e)) | Err(AttemptFail::Disk(e)) => return Err(e),
                Err(f) => {
                    records.push(make_record(cand, &f, t0.elapsed()));
                    fails.push(f);
                }
            }
        }
        Err(final_error(&fails, &records, "文件下载"))
    }

    /// 单线程下载（支持 Range 断点续传 + 慢速断链续传 + 60 秒无进展判死）。
    fn try_single(
        &self,
        cand: &Candidate,
        dest: &Path,
        size: Option<u64>,
        resume: bool,
        ctl: &TaskCtl,
    ) -> Result<(), AttemptFail> {
        let part = part_path(dest);
        let mut resume = resume;
        let mut restarts = 0u32;
        let mut short_eof = 0u32;
        loop {
            ctl.checkpoint().map_err(AttemptFail::Cancelled)?;
            if !resume {
                let _ = fs::remove_file(&part);
                resume = true;
            }
            let mut written = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
            if let Some(total) = size {
                if written > total {
                    let _ = fs::remove_file(&part);
                    written = 0;
                }
                if total > 0 && written == total {
                    fs::rename(&part, dest).map_err(disk_err)?;
                    return Ok(());
                }
            }
            let agent = agent_for(&cand.url, CONNECT_TIMEOUT, None, Some(STALL_DEADLINE));
            let mut req = agent.get(&cand.url);
            if written > 0 {
                req = req.set("Range", &format!("bytes={written}-"));
            }
            let resp = match req.call() {
                Ok(r) => r,
                Err(ureq::Error::Status(416, _)) => {
                    // 416：从头重来一次（仍单线程），再不行按 Range 不支持降级
                    let _ = fs::remove_file(&part);
                    if restarts == 0 {
                        restarts += 1;
                        resume = false;
                        continue;
                    }
                    return Err(AttemptFail::RangeNotSupported);
                }
                Err(ureq::Error::Status(code, _)) => return Err(self.classify_http(cand, code)),
                Err(_) => return Err(AttemptFail::Network),
            };
            let status = resp.status();
            if status == 416 {
                let _ = fs::remove_file(&part);
                if restarts == 0 {
                    restarts += 1;
                    resume = false;
                    continue;
                }
                return Err(AttemptFail::RangeNotSupported);
            }
            let append = status == 206;
            if !append {
                // 200：服务端忽略 Range，从头写
                written = 0;
            }
            let total = size.unwrap_or_else(|| {
                resp.header("Content-Length")
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(0)
            });
            let mut file = if append {
                fs::OpenOptions::new().create(true).append(true).open(&part)
            } else {
                File::create(&part)
            }
            .map_err(disk_err)?;
            let mut reader = resp.into_reader();
            let outcome = pump_stream(&mut reader, &mut file, ctl, total, None, u64::MAX)?;
            drop(file);
            let now_len = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
            if let Some(total) = size {
                if now_len == total {
                    fs::rename(&part, dest).map_err(disk_err)?;
                    return Ok(());
                }
                if now_len > total {
                    let _ = fs::remove_file(&part);
                    return Err(AttemptFail::Network);
                }
                if outcome.eof {
                    // 服务端提前关连接：从 Range 续传，连续多次无进展则判失败
                    short_eof += 1;
                    if short_eof > 3 {
                        return Err(AttemptFail::Network);
                    }
                } else {
                    short_eof = 0; // 慢速断链：从 Range 续传，不从头下
                }
                continue;
            }
            if outcome.eof {
                fs::rename(&part, dest).map_err(disk_err)?;
                return Ok(());
            }
        }
    }

    /// 多线程分片下载：先预检 Range 支持，再按并发上限切分，逐片 Range 拉取后合并。
    fn try_multithread(
        &self,
        cand: &Candidate,
        dest: &Path,
        size: u64,
        ctl: &TaskCtl,
    ) -> Result<(), AttemptFail> {
        if size == 0 {
            return Err(AttemptFail::RangeNotSupported);
        }
        // 预检：Range: bytes=0-0 必须返回 206 且 Content-Range 总大小与清单一致。
        let agent = agent_for(&cand.url, CONNECT_TIMEOUT, None, Some(STALL_DEADLINE));
        let resp = match agent.get(&cand.url).set("Range", "bytes=0-0").call() {
            Ok(r) => r,
            Err(ureq::Error::Status(416, _)) => return Err(AttemptFail::RangeNotSupported),
            Err(ureq::Error::Status(code, _)) => return Err(self.classify_http(cand, code)),
            Err(_) => return Err(AttemptFail::Network),
        };
        match resp.status() {
            206 => {}
            416 => return Err(AttemptFail::RangeNotSupported),
            200 => return Err(AttemptFail::RangeNotSupported), // 服务端忽略 Range
            other => return Err(self.classify_http(cand, other)),
        }
        let total_matches = resp
            .header("Content-Range")
            .and_then(|v| v.rsplit('/').next())
            .and_then(|s| s.parse::<u64>().ok())
            .map(|t| t == size)
            .unwrap_or(false);
        if !total_matches {
            // ContentLength 与预期不符 → 降级单线程（4.7.6(c)）
            return Err(AttemptFail::RangeNotSupported);
        }
        drop(resp);

        let parts = self.concurrency.min(size as usize).max(1);
        let chunk = size.div_ceil(parts as u64);
        let shared = AtomicU64::new(0);
        let results: Mutex<Vec<Result<(), AttemptFail>>> = Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for i in 0..parts {
                let start = i as u64 * chunk;
                if start >= size {
                    break;
                }
                let end = ((i as u64 + 1) * chunk).min(size) - 1;
                let p = chunk_path(dest, i);
                let shared_ref = &shared;
                let results_ref = &results;
                scope.spawn(move || {
                    let r = self.download_chunk(cand, start, end, &p, shared_ref, size, ctl);
                    if let Ok(mut g) = results_ref.lock() {
                        g.push(r);
                    }
                });
            }
        });
        let results = results.into_inner().unwrap_or_default();
        let mut range_unsupported = false;
        for r in &results {
            match r {
                Ok(()) => {}
                Err(AttemptFail::RangeNotSupported) => range_unsupported = true,
                Err(AttemptFail::Cancelled(e)) => {
                    self.cleanup_chunks(dest);
                    return Err(AttemptFail::Cancelled(e.clone()));
                }
                Err(AttemptFail::Disk(e)) => {
                    self.cleanup_chunks(dest);
                    return Err(AttemptFail::Disk(e.clone()));
                }
                Err(AttemptFail::Network) => {
                    self.cleanup_chunks(dest);
                    return Err(AttemptFail::Network);
                }
                Err(AttemptFail::Http(c)) => {
                    self.cleanup_chunks(dest);
                    return Err(AttemptFail::Http(*c));
                }
            }
        }
        if range_unsupported {
            self.cleanup_chunks(dest);
            return Err(AttemptFail::RangeNotSupported);
        }
        // 合并分片（合并失败 → 禁源，规则 3）
        let mut out = match File::create(dest) {
            Ok(f) => f,
            Err(e) => {
                self.cleanup_chunks(dest);
                return Err(disk_err(e));
            }
        };
        for i in 0..parts {
            let p = chunk_path(dest, i);
            let mut f = match File::open(&p) {
                Ok(f) => f,
                Err(_) => {
                    self.cleanup_chunks(dest);
                    let _ = fs::remove_file(dest);
                    self.ban(&cand.source_id);
                    return Err(AttemptFail::Network);
                }
            };
            if let Err(e) = std::io::copy(&mut f, &mut out) {
                self.cleanup_chunks(dest);
                let _ = fs::remove_file(dest);
                return Err(disk_err(e));
            }
            let _ = fs::remove_file(&p);
        }
        let _ = out.flush();
        drop(out);
        let len = fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
        if len != size {
            let _ = fs::remove_file(dest);
            self.ban(&cand.source_id); // 数据异常 / 合并失败禁源
            return Err(AttemptFail::Network);
        }
        Ok(())
    }

    fn cleanup_chunks(&self, dest: &Path) {
        for i in 0..self.concurrency {
            let _ = fs::remove_file(chunk_path(dest, i));
        }
    }

    /// 下载单个分片 [start, end] 到 out_path（分片内也支持 Range 续传与慢速断链续传）。
    #[allow(clippy::too_many_arguments)]
    fn download_chunk(
        &self,
        cand: &Candidate,
        start: u64,
        end: u64,
        out_path: &Path,
        shared_done: &AtomicU64,
        total_size: u64,
        ctl: &TaskCtl,
    ) -> Result<(), AttemptFail> {
        let chunk_len = end - start + 1;
        let mut short_eof = 0u32;
        loop {
            ctl.checkpoint().map_err(AttemptFail::Cancelled)?;
            let written = fs::metadata(out_path).map(|m| m.len()).unwrap_or(0);
            if written >= chunk_len {
                return Ok(());
            }
            let abs_start = start + written;
            let remaining = chunk_len - written;
            let agent = agent_for(&cand.url, CONNECT_TIMEOUT, None, Some(STALL_DEADLINE));
            let resp = match agent
                .get(&cand.url)
                .set("Range", &format!("bytes={abs_start}-{end}"))
                .call()
            {
                Ok(r) => r,
                Err(ureq::Error::Status(416, _)) => return Err(AttemptFail::RangeNotSupported),
                Err(ureq::Error::Status(code, _)) => return Err(self.classify_http(cand, code)),
                Err(_) => return Err(AttemptFail::Network),
            };
            match resp.status() {
                206 => {}
                416 => return Err(AttemptFail::RangeNotSupported),
                200 => return Err(AttemptFail::RangeNotSupported),
                other => return Err(self.classify_http(cand, other)),
            }
            let mut file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(out_path)
                .map_err(disk_err)?;
            let mut reader = resp.into_reader();
            let outcome = pump_stream(
                &mut reader,
                &mut file,
                ctl,
                total_size,
                Some(shared_done),
                remaining,
            )?;
            drop(file);
            let now = fs::metadata(out_path).map(|m| m.len()).unwrap_or(0);
            if now >= chunk_len {
                return Ok(());
            }
            if outcome.eof {
                short_eof += 1;
                if short_eof > 3 {
                    return Err(AttemptFail::Network);
                }
            } else {
                short_eof = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task::TaskManager;
    use crate::testutil::TestDir;
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::AtomicUsize;

    struct Req {
        path: String,
        range: Option<(u64, u64)>,
    }

    struct Resp {
        status: u16,
        body: Vec<u8>,
        content_range: Option<String>,
    }

    impl Resp {
        fn ok(body: Vec<u8>) -> Self {
            Self {
                status: 200,
                body,
                content_range: None,
            }
        }
        fn status(code: u16) -> Self {
            Self {
                status: code,
                body: Vec::new(),
                content_range: None,
            }
        }
    }

    /// 本地假 HTTP 服务：支持 Range（206）、可编程状态/响应；每个连接独立线程以便并发分片。
    struct FakeServer {
        base: String,
        hits: Arc<Mutex<Vec<(String, Option<(u64, u64)>)>>>,
    }

    impl FakeServer {
        fn start<F>(handler: F) -> Self
        where
            F: Fn(&Req, usize) -> Resp + Send + Sync + 'static,
        {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let hits: Arc<Mutex<Vec<(String, Option<(u64, u64)>)>>> =
                Arc::new(Mutex::new(Vec::new()));
            let hits2 = hits.clone();
            let handler = Arc::new(handler);
            let counter = Arc::new(AtomicUsize::new(0));
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { break };
                    let hits = hits2.clone();
                    let handler = handler.clone();
                    let counter = counter.clone();
                    std::thread::spawn(move || {
                        handle_conn(stream, &*handler, &hits, &counter);
                    });
                }
            });
            Self {
                base: format!("http://{addr}"),
                hits,
            }
        }

        fn url(&self, path: &str) -> String {
            format!("{}{}", self.base, path)
        }

        fn hits(&self) -> Vec<(String, Option<(u64, u64)>)> {
            self.hits.lock().unwrap().clone()
        }
    }

    fn handle_conn(
        mut stream: TcpStream,
        handler: &dyn Fn(&Req, usize) -> Resp,
        hits: &Mutex<Vec<(String, Option<(u64, u64)>)>>,
        counter: &AtomicUsize,
    ) {
        use std::io::{Read, Write};
        let mut buf = Vec::new();
        let mut tmp = [0u8; 1024];
        loop {
            let Ok(n) = stream.read(&mut tmp) else { return };
            if n == 0 {
                return;
            }
            buf.extend_from_slice(&tmp[..n]);
            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        let text = String::from_utf8_lossy(&buf).to_string();
        let line = text.lines().next().unwrap_or("");
        let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
        let range = text.lines().find_map(|l| {
            let lower = l.to_ascii_lowercase();
            if let Some(rest) = lower.strip_prefix("range: bytes=") {
                let (a, b) = rest.split_once('-')?;
                let start = a.trim().parse::<u64>().ok()?;
                let end = if b.trim().is_empty() {
                    u64::MAX
                } else {
                    b.trim().parse::<u64>().ok()?
                };
                Some((start, end))
            } else {
                None
            }
        });
        hits.lock().unwrap().push((path.clone(), range));
        let idx = counter.fetch_add(1, Ordering::SeqCst);
        let resp = handler(&Req { path, range }, idx);
        let mut head = format!("HTTP/1.1 {} X\r\n", resp.status);
        if let Some(cr) = resp.content_range {
            head.push_str(&format!("Content-Range: {cr}\r\n"));
        }
        head.push_str(&format!(
            "Content-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            resp.body.len()
        ));
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(&resp.body);
    }

    fn range_resp(full: &[u8], range: Option<(u64, u64)>) -> Resp {
        match range {
            Some((start, end)) => {
                let end = end.min(full.len().saturating_sub(1) as u64);
                if start as usize >= full.len() {
                    return Resp::status(416);
                }
                let slice = full[start as usize..=end as usize].to_vec();
                Resp {
                    status: 206,
                    body: slice,
                    content_range: Some(format!("bytes {start}-{end}/{}", full.len())),
                }
            }
            None => Resp::ok(full.to_vec()),
        }
    }

    fn body(n: usize, seed: u8) -> Vec<u8> {
        (0..n).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect()
    }

    fn sha1_of(data: &[u8]) -> String {
        let mut h = Sha1Compat::new();
        h.update(data);
        h.hex()
    }

    fn hashes(data: &[u8]) -> Vec<ExpectedHash> {
        vec![ExpectedHash {
            alg: HashAlg::Sha1,
            hex: sha1_of(data),
        }]
    }

    fn channel_manager() -> (TaskManager, std::sync::mpsc::Receiver<crate::task::TaskEvent>) {
        let mgr = TaskManager::new();
        let (tx, rx) = std::sync::mpsc::channel();
        mgr.set_emitter(move |evt| {
            let _ = tx.send(evt.clone());
        });
        (mgr, rx)
    }

    /// 借测试控制句柄执行给定闭包。
    fn run_with_ctl<T, F: FnOnce(&TaskCtl) -> T>(f: F) -> T {
        let ctl = TaskCtl::test_ctl();
        f(&ctl)
    }

    fn test_engine() -> DownloadEngine {
        DownloadEngine::official_only(TEST_CONCURRENCY)
            .allow_host("127.0.0.1")
            .with_mt_min_size(1024)
    }

    #[test]
    fn candidates_put_official_last_and_replace_prefix() {
        let mirror = DownloadSource {
            id: "bmclapi".into(),
            kind: SourceKind::Mirror,
            base_url: "https://bmclapi.example".into(),
            replaces: vec!["https://piston-meta.mojang.com".into()],
        };
        let engine = DownloadEngine::new(
            vec![mirror.clone(), DownloadSource::official()],
            TEST_CONCURRENCY,
            vec![],
        );
        let cands = engine.candidates("https://piston-meta.mojang.com/v1/packages/x/1.20.1.json");
        assert_eq!(cands.len(), 2);
        assert_eq!(cands[0].source_id, "bmclapi");
        assert_eq!(cands[0].url, "https://bmclapi.example/v1/packages/x/1.20.1.json");
        assert_eq!(cands[1].source_id, "official");

        // 未匹配前缀的 URL：镜像不参与，官方兜底
        let cands = engine.candidates("https://resources.download.minecraft.net/ab/abcd");
        assert_eq!(cands.len(), 1);
        assert_eq!(cands[0].source_id, "official");

        // 首选源里没有官方时也强制补上官方兜底（规则 1）
        let engine = DownloadEngine::new(vec![mirror], TEST_CONCURRENCY, vec![]);
        let cands = engine.candidates("https://piston-meta.mojang.com/a");
        assert!(cands.iter().any(|c| c.kind.is_official()));
    }

    #[test]
    fn url_validation_rejects_file_and_private_hosts_unless_whitelisted() {
        let engine = DownloadEngine::official_only(TEST_CONCURRENCY);
        assert!(engine.url_allowed("file:///etc/passwd").is_err());
        assert!(engine.url_allowed("http://127.0.0.1:8080/a").is_err());
        assert!(engine.url_allowed("http://192.168.1.2/a").is_err());
        assert!(engine.url_allowed("http://10.0.0.1/a").is_err());
        assert!(engine.url_allowed("http://localhost/a").is_err());
        assert!(engine.url_allowed("https://launchermeta.mojang.com/a").is_ok());
        let allowed = DownloadEngine::official_only(TEST_CONCURRENCY).allow_host("127.0.0.1");
        assert!(allowed.url_allowed("http://127.0.0.1:8080/a").is_ok());
    }

    #[test]
    fn status_classification_follows_ban_table() {
        assert_eq!(classify_status(404, SourceKind::Official), StatusClass::NextBan);
        assert_eq!(classify_status(502, SourceKind::Mirror), StatusClass::NextBan);
        // 403/429：镜像不禁、官方禁
        assert_eq!(classify_status(403, SourceKind::Mirror), StatusClass::NextNoBan);
        assert_eq!(classify_status(429, SourceKind::Mirror), StatusClass::NextNoBan);
        assert_eq!(classify_status(403, SourceKind::Official), StatusClass::NextBan);
        assert_eq!(classify_status(429, SourceKind::Official), StatusClass::NextBan);
        // 416：降级单线程，不计失败、不禁源
        assert_eq!(classify_status(416, SourceKind::Official), StatusClass::RangeNotSupported);
    }

    #[test]
    fn download_skips_existing_valid_and_redownloads_corrupted() {
        let data = body(4096, 7);
        let served = data.clone();
        let server = FakeServer::start(move |req, _| range_resp(&served, req.range));
        let dir = TestDir::new("dl-skip");
        let dest = dir.path().join("a.bin");
        let engine = test_engine();
        let h = hashes(&data);

        run_with_ctl(|ctl| {
            engine.download_file(&server.url("/a.bin"), &dest, &h, Some(data.len() as u64), ctl)
        })
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), data);
        let hits_after_first = server.hits().len();
        assert!(hits_after_first >= 1);

        // 再次下载：已存在且哈希一致 → 直接跳过，不再发请求
        run_with_ctl(|ctl| {
            engine.download_file(&server.url("/a.bin"), &dest, &h, Some(data.len() as u64), ctl)
        })
        .unwrap();
        assert_eq!(server.hits().len(), hits_after_first, "哈希一致应跳过不重下");

        // 改坏文件：重装时识别哈希不符并重下修复
        fs::write(&dest, b"corrupted").unwrap();
        run_with_ctl(|ctl| {
            engine.download_file(&server.url("/a.bin"), &dest, &h, Some(data.len() as u64), ctl)
        })
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), data);
        assert!(server.hits().len() > hits_after_first);
    }

    #[test]
    fn download_resumes_from_partial_with_range() {
        let data = body(8192, 3);
        let served = data.clone();
        let server = FakeServer::start(move |req, _| range_resp(&served, req.range));
        let dir = TestDir::new("dl-resume");
        let dest = dir.path().join("r.bin");
        let part = part_path(&dest);
        fs::write(&part, &data[..2048]).unwrap();
        let engine = test_engine();

        run_with_ctl(|ctl| {
            engine.download_file(
                &server.url("/r.bin"),
                &dest,
                &hashes(&data),
                Some(data.len() as u64),
                ctl,
            )
        })
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), data);
        // 首个小文件请求可能走单线程（< mt_min_size? 8192 >= 1024 走多线程）
        // 无论如何，服务端必须见到从非 0 偏移开始的 Range 请求（断点续传）。
        let saw_resume = server.hits().iter().any(|(_, r)| matches!(r, Some((s, _)) if *s >= 2048));
        assert!(saw_resume, "应出现从已有分片偏移续传的 Range 请求：{:?}", server.hits());
    }

    #[test]
    fn mirror_429_not_banned_and_official_succeeds() {
        let data = body(2048, 5);
        let mirror = FakeServer::start(|_, _| Resp::status(429));
        let official = {
            let served = data.clone();
            FakeServer::start(move |req, _| range_resp(&served, req.range))
        };
        let mirror_src = DownloadSource {
            id: "mirror-a".into(),
            kind: SourceKind::Mirror,
            base_url: mirror.base.clone(),
            replaces: vec![official.base.clone()],
        };
        let engine = DownloadEngine::new(
            vec![mirror_src, DownloadSource::official()],
            TEST_CONCURRENCY,
            vec!["127.0.0.1".into()],
        )
        .with_mt_min_size(1024);
        let dir = TestDir::new("dl-429");
        let dest = dir.path().join("m.bin");

        run_with_ctl(|ctl| {
            engine.download_file(
                &official.url("/m.bin"),
                &dest,
                &hashes(&data),
                Some(data.len() as u64),
                ctl,
            )
        })
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), data);
        assert!(!engine.is_banned("mirror-a"), "403/429 对镜像源不禁源");
    }

    #[test]
    fn mirror_404_is_banned_and_official_succeeds() {
        let data = body(2048, 6);
        let mirror = FakeServer::start(|_, _| Resp::status(404));
        let official = {
            let served = data.clone();
            FakeServer::start(move |req, _| range_resp(&served, req.range))
        };
        let mirror_src = DownloadSource {
            id: "mirror-b".into(),
            kind: SourceKind::Mirror,
            base_url: mirror.base.clone(),
            replaces: vec![official.base.clone()],
        };
        let engine = DownloadEngine::new(
            vec![mirror_src, DownloadSource::official()],
            TEST_CONCURRENCY,
            vec!["127.0.0.1".into()],
        )
        .with_mt_min_size(1024);
        let dir = TestDir::new("dl-404");
        let dest = dir.path().join("m.bin");

        run_with_ctl(|ctl| {
            engine.download_file(
                &official.url("/m.bin"),
                &dest,
                &hashes(&data),
                Some(data.len() as u64),
                ctl,
            )
        })
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), data);
        assert!(engine.is_banned("mirror-b"), "404 应禁源");
    }

    #[test]
    fn range_416_degrades_to_single_thread_without_ban() {
        let data = body(4096, 9);
        let served = data.clone();
        // 带 Range 的请求一律 416，不带 Range 的整文件请求返回 200（不支持分段）。
        let server = FakeServer::start(move |req, _| {
            if req.range.is_some() {
                Resp::status(416)
            } else {
                Resp::ok(served.clone())
            }
        });
        let src = DownloadSource {
            id: "no-range".into(),
            kind: SourceKind::Mirror,
            base_url: server.base.clone(),
            replaces: vec!["https://mock-official.invalid".into()],
        };
        let engine = DownloadEngine::new(
            vec![src, DownloadSource::official()],
            TEST_CONCURRENCY,
            vec!["127.0.0.1".into()],
        )
        .with_mt_min_size(1024);
        let dir = TestDir::new("dl-416");
        let dest = dir.path().join("n.bin");

        run_with_ctl(|ctl| {
            engine.download_file(
                "https://mock-official.invalid/n.bin",
                &dest,
                &hashes(&data),
                Some(data.len() as u64),
                ctl,
            )
        })
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), data);
        assert!(!engine.is_banned("no-range"), "416 降级单线程，不计失败、不禁源");
    }

    #[test]
    fn hash_mismatch_retries_once_then_succeeds() {
        let good = body(2048, 11);
        let bad = body(2048, 99);
        let good2 = good.clone();
        // 第一次传输给坏数据，第二次给正确数据（验证“校验失败重试 1 次”）。
        let server = FakeServer::start(move |req, idx| {
            if idx < 3 {
                range_resp(&bad, req.range)
            } else {
                range_resp(&good2, req.range)
            }
        });
        let dir = TestDir::new("dl-retry-hash");
        let dest = dir.path().join("h.bin");
        let engine = test_engine();
        run_with_ctl(|ctl| {
            engine.download_file(&server.url("/h.bin"), &dest, &hashes(&good), Some(good.len() as u64), ctl)
        })
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), good);
    }

    #[test]
    fn hash_mismatch_twice_is_hash_mismatch_error() {
        let good = body(2048, 12);
        let bad = body(2048, 77);
        let bad2 = bad.clone();
        let server = FakeServer::start(move |req, _| range_resp(&bad2, req.range));
        let dir = TestDir::new("dl-bad-hash");
        let dest = dir.path().join("h.bin");
        let engine = test_engine();
        let err = run_with_ctl(|ctl| {
            engine.download_file(&server.url("/h.bin"), &dest, &hashes(&good), Some(good.len() as u64), ctl)
        })
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::HashMismatch);
    }

    #[test]
    fn missing_hash_is_rejected() {
        let dir = TestDir::new("dl-nohash");
        let dest = dir.path().join("x.bin");
        let engine = test_engine();
        let err = run_with_ctl(|ctl| {
            engine.download_file("https://example.invalid/x.bin", &dest, &[], None, ctl)
        })
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::HashMismatch);
    }

    #[test]
    fn all_candidates_network_failure_reports_network_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener); // 无服务端口
        let dir = TestDir::new("dl-dead");
        let dest = dir.path().join("d.bin");
        let engine = test_engine();
        let err = run_with_ctl(|ctl| {
            engine.download_file(
                &format!("http://{addr}/d.bin"),
                &dest,
                &hashes(b"abc"),
                Some(3),
                ctl,
            )
        })
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::NetworkTimeout);
    }

    #[test]
    fn multithread_download_splits_chunks_and_verifies() {
        let data = body(8192, 21);
        let served = data.clone();
        let server = FakeServer::start(move |req, _| range_resp(&served, req.range));
        let dir = TestDir::new("dl-mt");
        let dest = dir.path().join("mt.bin");
        let engine = test_engine(); // 并发 4、阈值 1024
        run_with_ctl(|ctl| {
            engine.download_file(&server.url("/mt.bin"), &dest, &hashes(&data), Some(data.len() as u64), ctl)
        })
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), data);
        let range_hits = server
            .hits()
            .iter()
            .filter(|(_, r)| r.is_some())
            .count();
        assert!(range_hits >= 4, "应发出多个分片 Range 请求，实际：{range_hits}");
    }

    #[test]
    fn failure_detail_lists_attempted_source_reason_and_elapsed() {
        let server = FakeServer::start(|_, _| Resp::status(500));
        let dir = TestDir::new("dl-detail-500");
        let dest = dir.path().join("x.bin");
        let engine = test_engine();
        let err = run_with_ctl(|ctl| {
            engine.download_file(&server.url("/x.bin"), &dest, &hashes(b"abc"), Some(3), ctl)
        })
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::DownloadFailed);
        let detail = err.detail.expect("应填充 error.detail");
        assert!(detail.contains("官方源"), "detail 应包含源：{detail}");
        assert!(detail.contains("HTTP 500"), "detail 应包含失败原因：{detail}");
        assert!(detail.contains("耗时"), "detail 应包含耗时：{detail}");
        assert!(!detail.contains("/x.bin"), "detail 不应含完整路径：{detail}");
    }

    #[test]
    fn network_failure_detail_lists_reason() {
        let dead = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let a = l.local_addr().unwrap();
            drop(l);
            format!("http://{a}")
        };
        let engine = DownloadEngine::official_only(TEST_CONCURRENCY).allow_host("127.0.0.1");
        let dir = TestDir::new("dl-detail-net");
        let dest = dir.path().join("y.bin");
        let err = run_with_ctl(|ctl| {
            engine.download_file(&format!("{dead}/y.bin"), &dest, &hashes(b"abc"), Some(3), ctl)
        })
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::NetworkTimeout);
        let detail = err.detail.expect("应填充 error.detail");
        assert!(
            detail.contains("官方源") && detail.contains("连接失败或超时") && detail.contains("耗时"),
            "detail={detail}"
        );
    }
}
