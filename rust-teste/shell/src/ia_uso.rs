//! Uso de agentes de IA na barra de menus (somente leitura de arquivos locais: logs, cache e plugins de IDE).
//! Cada agente tem janelas próprias e independentes (multi-seleção):
//!   - GitHub Copilot: apenas mensal (`mo`)
//!   - Codex: `5h` e semanal (`wk`)
//!   - Antigravity: `5h` e semanal (`wk`), filtrando apenas modelos nativos Gemini
//!   - Claude Code: `5h` e semanal (`wk`)
//! Desligado por padrão: sem nenhuma chave ligada, não cria thread nem lê disco.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, Once};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use comum::tr;
use comum::windows::Win32::Foundation::{HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use comum::windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime, GetTickCount64};
use comum::windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};
use comum::windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::shell;

pub const KEY_COPILOT: &str = "barra_ia_copilot";
pub const KEY_CODEX: &str = "barra_ia_codex";
pub const KEY_ANTIGRAVITY: &str = "barra_ia_antigravity";
pub const KEY_CLAUDE: &str = "barra_ia_claude";
pub const KEY_ESTILO: &str = "barra_ia_estilo";
pub const KEY_MODO: &str = "barra_ia_modo";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Estilo {
    Anel,    // progresso circular (padrão)
    Barra,   // barra horizontal
    Percent, // porcentagem %
}

impl Estilo {
    pub fn from_setting(s: &str) -> Self {
        match s {
            "barra" => Self::Barra,
            "percent" => Self::Percent,
            _ => Self::Anel,
        }
    }
}

pub fn current_estilo() -> Estilo {
    Estilo::from_setting(&shell::setting(KEY_ESTILO, "anel"))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Modo {
    Usado,    // cota usada (padrão)
    Restante, // cota restante
}

impl Modo {
    pub fn from_setting(s: &str) -> Self {
        match s {
            "restante" => Self::Restante,
            _ => Self::Usado,
        }
    }
}

pub fn current_modo() -> Modo {
    Modo::from_setting(&shell::setting(KEY_MODO, "usado"))
}

const BIT_COPILOT: u32 = 1 << 0;
const BIT_CODEX: u32 = 1 << 1;
const BIT_ANTIGRAVITY: u32 = 1 << 2;
const BIT_CLAUDE: u32 = 1 << 3;

const SECS_5H: i64 = 5 * 3600;
const SECS_WK: i64 = 7 * 86_400;
const SECS_MO: i64 = 30 * 86_400;

const REFRESH_MS: u64 = 30_000;

// Referências locais para o arco de progresso quando o provedor não grava % de cota em disco
const COPILOT_MO_REF_REQS: f32 = 300.0;
const GEMINI_5H_REF_TOKENS: f32 = 25_000_000.0;
const GEMINI_WK_REF_TOKENS: f32 = 300_000_000.0;
const CLAUDE_5H_REF_TOKENS: f32 = 25_000_000.0;
const CLAUDE_WK_REF_TOKENS: f32 = 250_000_000.0;

#[derive(Clone, PartialEq, Debug)]
pub struct RingUso {
    pub label: &'static str,        // rótulo curto dentro do anel: "5h" | "wk" | "mo"
    pub title: &'static str,        // rótulo acima da barra/%/restante e no painel: "5h" | "Week" | "Month"
    pub fraction: Option<f32>,      // 0.0..=1.0 (usado)
    pub pct_text: String,           // "16%", "87%", "–"
    pub remaining_text: String,     // "3.0M", "288", "84%", "–"
    pub metric_text: String,        // "99M tokens", "12 / 300 reqs"
    pub reset_text: Option<String>, // "reinicia em 2d 6h"
    pub detalhe: String,
}

#[derive(Clone, PartialEq, Debug)]
pub struct AgentGroup {
    pub slug: &'static str,  // "copilot" | "codex" | "antigravity" | "claude"
    pub sigla: &'static str, // fallback curto se o SVG não existir
    pub nome: &'static str,
    pub plan: Option<String>,
    pub price: Option<String>,
    pub rings: Vec<RingUso>,
}

pub fn format_plan_price(plan: &str) -> Option<String> {
    let p = match plan.trim().to_ascii_lowercase().as_str() {
        "chatgpt free" | "claude free" | "copilot free" | "copilot student" | "gemini code assist for individuals" => "$0/mo",
        "chatgpt go" => "$8/mo",
        "chatgpt plus" => "$20/mo",
        "chatgpt pro" => "$100+/mo",
        "chatgpt pro 100" => "$100/mo",
        "chatgpt pro 200" => "$200/mo",
        "chatgpt pro 500" => "$500/mo",
        "chatgpt team" => "$25/mo",
        "claude pro" => "$20/mo",
        "claude max" => "$100+/mo",
        "claude max 5x" => "$100/mo",
        "claude max 20x" => "$200/mo",
        "claude team" => "$25+/mo",
        "google ai plus" => "$8/mo",
        "google ai pro" => "$20/mo",
        "google ai ultra" => "$100+/mo",
        "copilot pro" => "$10/mo",
        "copilot pro+" => "$39/mo",
        "copilot max" => "$100/mo",
        "copilot business" => "$19/mo",
        "copilot enterprise" => "$39/mo",
        _ => return None,
    };
    Some(p.to_string())
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Snapshot {
    pub mask: u32,
    pub groups: Vec<AgentGroup>,
}

static MASK_REQ: AtomicU32 = AtomicU32::new(0);
static FORCE_REQ: AtomicBool = AtomicBool::new(false);
static LAST_POLL_MS: AtomicU64 = AtomicU64::new(0);
static LAST_MASK: AtomicU32 = AtomicU32::new(u32::MAX);
static EV_HANDLE: AtomicIsize = AtomicIsize::new(0);
static BAR_HWND: AtomicIsize = AtomicIsize::new(0);
static BAR_MSG: AtomicU32 = AtomicU32::new(0);
static WORKER: Once = Once::new();
static SNAP: Mutex<Option<Snapshot>> = Mutex::new(None);

pub fn active_mask() -> u32 {
    let b = |k: &str, m: u32| if shell::setting(k, "0") == "1" { m } else { 0 };
    b(KEY_COPILOT, BIT_COPILOT)
        | b(KEY_CODEX, BIT_CODEX)
        | b(KEY_ANTIGRAVITY, BIT_ANTIGRAVITY)
        | b(KEY_CLAUDE, BIT_CLAUDE)
}

/// Chamado periodicamente pela thread da barra de menus. Só acorda o leitor local quando há algum item ligado
/// e o intervalo de 30 s venceu (ou quando a seleção mudou).
pub fn poll(bar: HWND, msg: u32) {
    let mask = active_mask();
    MASK_REQ.store(mask, Ordering::Relaxed);
    if !bar.0.is_null() {
        BAR_HWND.store(bar.0 as isize, Ordering::Relaxed);
        BAR_MSG.store(msg, Ordering::Relaxed);
    }
    if mask == 0 {
        LAST_MASK.store(0, Ordering::Relaxed);
        return;
    }

    WORKER.call_once(|| {
        let ev = unsafe { CreateEventW(None, false, false, None).unwrap_or_default() };
        EV_HANDLE.store(ev.0 as isize, Ordering::Relaxed);
        std::thread::spawn(move || {
            let ev = HANDLE(EV_HANDLE.load(Ordering::Relaxed) as *mut c_void);
            while unsafe { WaitForSingleObject(ev, u32::MAX) } == WAIT_OBJECT_0 {
                let m = MASK_REQ.load(Ordering::Relaxed);
                if m == 0 {
                    continue;
                }
                let snap = collect_snapshot(m);
                let mudou = {
                    let mut g = SNAP.lock().unwrap_or_else(|e| e.into_inner());
                    let ch = g.as_ref() != Some(&snap);
                    *g = Some(snap);
                    ch
                };
                if mudou {
                    let h = BAR_HWND.load(Ordering::Relaxed);
                    let m_id = BAR_MSG.load(Ordering::Relaxed);
                    if h != 0 && m_id != 0 {
                        unsafe {
                            let _ = PostMessageW(HWND(h as *mut c_void), m_id, WPARAM(0), LPARAM(0));
                        }
                    }
                }
            }
        });
    });

    let prev = LAST_MASK.swap(mask, Ordering::Relaxed);
    let now_ms = unsafe { GetTickCount64() };
    let last_ms = LAST_POLL_MS.load(Ordering::Relaxed);
    let forced = FORCE_REQ.swap(false, Ordering::Relaxed);
    if forced || prev != mask || last_ms == 0 || now_ms.saturating_sub(last_ms) >= REFRESH_MS {
        LAST_POLL_MS.store(now_ms, Ordering::Relaxed);
        let ev = EV_HANDLE.load(Ordering::Relaxed);
        if ev != 0 {
            unsafe {
                let _ = SetEvent(HANDLE(ev as *mut c_void));
            }
        }
    }
}

pub fn force_refresh() {
    FORCE_REQ.store(true, Ordering::Relaxed);
    let ev = EV_HANDLE.load(Ordering::Relaxed);
    if ev != 0 {
        LAST_POLL_MS.store(unsafe { GetTickCount64() }, Ordering::Relaxed);
        unsafe {
            let _ = SetEvent(HANDLE(ev as *mut c_void));
        }
    }
}

/// Grupos prontos para desenhar na barra: cada agente ativo vem com seu ícone e 1 ou 2 anéis de progresso.
pub fn groups_for_bar() -> Vec<AgentGroup> {
    let mask = active_mask();
    if mask == 0 {
        return Vec::new();
    }
    let cached = SNAP.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(snap) = cached {
        if snap.mask == mask {
            return snap.groups;
        }
    }
    // Enquanto a primeira leitura local não termina, devolve placeholders com a estrutura certa
    let mut groups = Vec::new();
    let placeholder = |label: &'static str, title: &'static str, nome: &'static str| RingUso {
        label,
        title,
        fraction: None,
        pct_text: "–".to_string(),
        remaining_text: "–".to_string(),
        metric_text: tr("Lendo arquivos locais…"),
        reset_text: None,
        detalhe: format!("{nome} ({title}): {}", tr("Lendo arquivos locais…")),
    };
    if mask & BIT_COPILOT != 0 {
        groups.push(AgentGroup {
            slug: "copilot",
            sigla: "COP",
            nome: "GitHub Copilot",
            plan: None,
            price: None,
            rings: vec![placeholder("mo", "Month", "GitHub Copilot")],
        });
    }
    if mask & BIT_CODEX != 0 {
        groups.push(AgentGroup {
            slug: "codex",
            sigla: "CDX",
            nome: "Codex",
            plan: None,
            price: None,
            rings: vec![placeholder("5h", "5h", "Codex"), placeholder("wk", "Week", "Codex")],
        });
    }
    if mask & BIT_ANTIGRAVITY != 0 {
        groups.push(AgentGroup {
            slug: "antigravity",
            sigla: "AGY",
            nome: "Antigravity",
            plan: None,
            price: None,
            rings: vec![
                placeholder("5h", "5h", "Antigravity"),
                placeholder("wk", "Week", "Antigravity"),
            ],
        });
    }
    if mask & BIT_CLAUDE != 0 {
        groups.push(AgentGroup {
            slug: "claude",
            sigla: "CLD",
            nome: "Claude Code",
            plan: None,
            price: None,
            rings: vec![placeholder("5h", "5h", "Claude Code"), placeholder("wk", "Week", "Claude Code")],
        });
    }
    groups
}

fn collect_snapshot(mask: u32) -> Snapshot {
    let now = now_unix_secs();
    let mut groups = Vec::new();
    if mask & BIT_COPILOT != 0 {
        groups.push(read_copilot_group(now - SECS_MO));
    }
    if mask & BIT_CODEX != 0 {
        groups.push(read_codex_group(now, true, true));
    }
    if mask & BIT_ANTIGRAVITY != 0 {
        groups.push(read_antigravity_group(now, true, true));
    }
    if mask & BIT_CLAUDE != 0 {
        groups.push(read_claude_group(now, true, true));
    }
    Snapshot { mask, groups }
}

// ============================= Utilitários de data/hora e formato =============================

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn file_modified_unix(path: &Path) -> Option<i64> {
    let m = fs::metadata(path).ok()?.modified().ok()?;
    Some(m.duration_since(UNIX_EPOCH).ok()?.as_secs() as i64)
}

fn local_offset_secs() -> i64 {
    unsafe {
        let utc = GetSystemTime();
        let loc = GetLocalTime();
        let u = civil_to_unix(
            utc.wYear as i32,
            utc.wMonth as u32,
            utc.wDay as u32,
            utc.wHour as u32,
            utc.wMinute as u32,
            utc.wSecond as u32,
        );
        let l = civil_to_unix(
            loc.wYear as i32,
            loc.wMonth as u32,
            loc.wDay as u32,
            loc.wHour as u32,
            loc.wMinute as u32,
            loc.wSecond as u32,
        );
        l - u
    }
}

fn civil_to_unix(y: i32, m: u32, d: u32, hh: u32, mm: u32, ss: u32) -> i64 {
    let y = y as i64 - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 } as u64;
    let doy = (153 * mp + 2) / 5 + d as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe as i64 - 719_468;
    days * 86_400 + hh as i64 * 3600 + mm as i64 * 60 + ss as i64
}

fn parse_iso8601_unix(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 19 {
        return None;
    }
    if b[4] != b'-' || b[7] != b'-' || (b[10] != b'T' && b[10] != b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let y = s[0..4].parse::<i32>().ok()?;
    let mo = s[5..7].parse::<u32>().ok()?;
    let d = s[8..10].parse::<u32>().ok()?;
    let hh = s[11..13].parse::<u32>().ok()?;
    let mm = s[14..16].parse::<u32>().ok()?;
    let ss = s[17..19].parse::<u32>().ok()?;
    let mut unix = civil_to_unix(y, mo, d, hh, mm, ss);

    let mut i = 19;
    if i < b.len() && b[i] == b'.' {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
    }
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') && i + 6 <= b.len() && b[i + 3] == b':' {
        let sign = if b[i] == b'+' { 1i64 } else { -1i64 };
        let oh = s[i + 1..i + 3].parse::<i64>().ok()?;
        let om = s[i + 4..i + 6].parse::<i64>().ok()?;
        unix -= sign * (oh * 3600 + om * 60);
    }
    Some(unix)
}

fn parse_local_log_unix(line: &str, tz_offset: i64) -> Option<i64> {
    if line.len() < 19 {
        return None;
    }
    let b = line.as_bytes();
    if b[4] != b'-' || b[7] != b'-' || b[10] != b' ' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let y = line[0..4].parse::<i32>().ok()?;
    let mo = line[5..7].parse::<u32>().ok()?;
    let d = line[8..10].parse::<u32>().ok()?;
    let hh = line[11..13].parse::<u32>().ok()?;
    let mm = line[14..16].parse::<u32>().ok()?;
    let ss = line[17..19].parse::<u32>().ok()?;
    Some(civil_to_unix(y, mo, d, hh, mm, ss) - tz_offset)
}

pub fn format_compact(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.1}B", n as f64 / 1_000_000_000.0)
    } else if n >= 10_000_000 {
        format!("{}M", (n as f64 / 1_000_000.0).round() as u64)
    } else if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 10_000 {
        format!("{}K", (n as f64 / 1_000.0).round() as u64)
    } else if n >= 1_000 {
        format!("{:.1}K", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

fn format_reset_in(resets_at: i64, now: i64) -> Option<String> {
    if resets_at <= now {
        return None;
    }
    let diff = (resets_at - now) as u64;
    let days = diff / 86_400;
    let hours = (diff % 86_400) / 3600;
    let mins = (diff % 3600) / 60;
    if days > 0 {
        Some(format!("{days}d {hours}h"))
    } else if hours > 0 {
        Some(format!("{hours}h {mins}m"))
    } else {
        Some(format!("{mins}m"))
    }
}

/// Filtra modelos nativos do Gemini no Antigravity (exclui modelos de terceiros como Claude, GPT, etc.).
pub fn is_native_gemini_model(model: &str) -> bool {
    let m = model.trim().to_ascii_lowercase();
    let m = m.strip_prefix("models/").unwrap_or(&m);
    m.starts_with("gemini")
}

// ============================= Extratores leves de JSON =============================

fn json_str<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\":");
    let mut pos = 0;
    while let Some(idx) = s[pos..].find(&needle) {
        let rest = s[pos + idx + needle.len()..].trim_start();
        if let Some(after_q) = rest.strip_prefix('"') {
            if let Some(end) = after_q.find('"') {
                return Some(&after_q[..end]);
            }
        }
        pos += idx + needle.len();
    }
    None
}

fn json_u64(s: &str, key: &str) -> Option<u64> {
    let needle = format!("\"{key}\":");
    let idx = s.find(&needle)?;
    let rest = s[idx + needle.len()..].trim_start();
    let digits_len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits_len == 0 {
        return None;
    }
    rest[..digits_len].parse::<u64>().ok()
}

fn json_f64(s: &str, key: &str) -> Option<f64> {
    let needle = format!("\"{key}\":");
    let idx = s.find(&needle)?;
    let rest = s[idx + needle.len()..].trim_start();
    let num_len = rest
        .bytes()
        .take_while(|b| b.is_ascii_digit() || *b == b'.' || *b == b'-')
        .count();
    if num_len == 0 {
        return None;
    }
    rest[..num_len].parse::<f64>().ok()
}

fn json_obj<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\":");
    let idx = s.find(&needle)?;
    let rest = s[idx + needle.len()..].trim_start();
    if !rest.starts_with('{') {
        return None;
    }
    let mut depth = 0i32;
    let mut in_str = false;
    let mut esc = false;
    for (i, ch) in rest.char_indices() {
        if in_str {
            if esc {
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&rest[..=i]);
                }
            }
            _ => {}
        }
    }
    None
}

fn collect_files_recursive(dir: &Path, ext: &str, cutoff: Option<i64>, out: &mut Vec<(PathBuf, i64)>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            collect_files_recursive(&p, ext, cutoff, out);
        } else if ft.is_file() {
            let ok_ext = p
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case(ext));
            if !ok_ext {
                continue;
            }
            let mtime = file_modified_unix(&p).unwrap_or(0);
            if let Some(c) = cutoff {
                if mtime < c {
                    continue;
                }
            }
            out.push((p, mtime));
        }
    }
}

fn user_profile() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(PathBuf::from)
}

fn appdata_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(PathBuf::from)
}

// ============================= 1. GitHub Copilot (apenas mensal `mo`) =============================

fn extract_copilot_req_id(line: &str) -> Option<&str> {
    let idx = line.find("ccreq:")?;
    let rest = &line[idx + 6..];
    let end = rest.find(".copilotmd")?;
    let id = &rest[..end];
    if id.is_empty() || id.eq_ignore_ascii_case("latest") {
        return None;
    }
    Some(id)
}

fn empty_ring(label: &'static str, title: &'static str, nome: &'static str) -> RingUso {
    RingUso {
        label,
        title,
        fraction: None,
        pct_text: "–".to_string(),
        remaining_text: "–".to_string(),
        metric_text: tr("Sem dados locais"),
        reset_text: None,
        detalhe: format!("{nome} ({title}): {}", tr("Sem dados locais")),
    }
}

fn fetch_copilot_gh_cli(now: i64) -> Option<(Option<String>, Option<f32>, Option<u64>, Option<u64>, Option<String>)> {
    let out = Command::new("gh")
        .args([
            "api",
            "--hostname",
            "github.com",
            "copilot_internal/user",
            "--jq",
            "{copilot_plan,access_type_sku,quota_snapshots,monthly_quotas,limited_user_quotas,quota_reset_date_utc,quota_reset_date}",
        ])
        .env("GH_PROMPT_DISABLED", "1")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let body = String::from_utf8(out.stdout).ok()?;
    let sku = json_str(&body, "access_type_sku").unwrap_or("");
    let plan = if sku == "free_limited_copilot" {
        Some("Copilot Free".to_string())
    } else {
        match json_str(&body, "copilot_plan").unwrap_or("") {
            "free" => Some("Copilot Free".to_string()),
            "individual" => Some("Copilot Pro".to_string()),
            "individual_pro" => Some("Copilot Pro+".to_string()),
            "individual_edu" => Some("Copilot Student".to_string()),
            "individual_max" => Some("Copilot Max".to_string()),
            "business" => Some("Copilot Business".to_string()),
            "enterprise" => Some("Copilot Enterprise".to_string()),
            _ => None,
        }
    };

    let mut used_pct: Option<f32> = None;
    let mut ent_opt: Option<u64> = None;
    let mut rem_opt: Option<u64> = None;
    if let Some(snaps) = json_obj(&body, "quota_snapshots") {
        let try_snap = |name: &str| -> Option<(f32, Option<u64>, Option<u64>)> {
            let s = json_obj(snaps, name)?;
            if s.contains("\"unlimited\":true") {
                return None;
            }
            let ent = json_u64(s, "entitlement");
            if ent == Some(0) {
                return None;
            }
            let pr = json_f64(s, "percent_remaining")?;
            let used = (100.0 - pr).clamp(0.0, 100.0) as f32;
            let rem = json_u64(s, "remaining");
            Some((used, ent, rem))
        };
        if let Some((u, e, r)) = try_snap("premium_interactions") {
            used_pct = Some(u);
            ent_opt = e;
            rem_opt = r;
        } else if plan.as_deref() == Some("Copilot Free") {
            if let Some((u, e, r)) = try_snap("chat") {
                used_pct = Some(u);
                ent_opt = e;
                rem_opt = r;
            }
        }
    }
    if used_pct.is_none() && plan.as_deref() == Some("Copilot Free") {
        let tot = json_obj(&body, "monthly_quotas").and_then(|o| json_u64(o, "chat"));
        let rem = json_obj(&body, "limited_user_quotas").and_then(|o| json_u64(o, "chat"));
        if let (Some(t), Some(r)) = (tot, rem) {
            if t > 0 {
                used_pct = Some(((1.0 - r as f64 / t as f64) * 100.0).clamp(0.0, 100.0) as f32);
                ent_opt = Some(t);
                rem_opt = Some(r);
            }
        }
    }
    let reset = json_str(&body, "quota_reset_date_utc")
        .or_else(|| json_str(&body, "quota_reset_date"))
        .and_then(|s| parse_iso8601_unix(s).or_else(|| parse_iso8601_unix(&format!("{s}T00:00:00Z"))))
        .and_then(|ts| format_reset_in(ts, now))
        .map(|r| format!("{} {r}", tr("reinicia em")));
    if plan.is_none() && used_pct.is_none() {
        return None;
    }
    Some((plan, used_pct, ent_opt, rem_opt, reset))
}

fn read_copilot_group(cutoff_mo: i64) -> AgentGroup {
    let now = cutoff_mo + SECS_MO;
    // 1) Consulta exata via `gh api copilot_internal/user` (mesma fonte do DigiBoard)
    if let Some((plan, used_pct, ent, rem, reset)) = fetch_copilot_gh_cli(now) {
        let price = plan.as_deref().and_then(format_plan_price);
        let pct_f = used_pct.unwrap_or(0.0);
        let pct = pct_f.round() as u32;
        let metric = match (ent, rem) {
            (Some(e), Some(r)) => format!("{} / {} {}", e.saturating_sub(r), e, tr("req.")),
            _ => format!("{pct}%"),
        };
        let rem_text = rem.map(format_compact).unwrap_or_else(|| format!("{}%", 100u32.saturating_sub(pct)));
        return AgentGroup {
            slug: "copilot",
            sigla: "COP",
            nome: "GitHub Copilot",
            plan,
            price,
            rings: vec![RingUso {
                label: "mo",
                title: "Month",
                fraction: Some((pct_f / 100.0).clamp(0.0, 1.0)),
                pct_text: format!("{pct}%"),
                remaining_text: rem_text,
                metric_text: metric.clone(),
                reset_text: reset,
                detalhe: format!("GitHub Copilot (Month): {pct}% · {metric}"),
            }],
        };
    }

    // 2) Fallback offline: logs locais do VS Code
    let Some(appdata) = appdata_dir() else {
        return AgentGroup {
            slug: "copilot",
            sigla: "COP",
            nome: "GitHub Copilot",
            plan: None,
            price: None,
            rings: vec![empty_ring("mo", "Month", "GitHub Copilot")],
        };
    };
    let log_roots = [
        appdata.join("Code").join("logs"),
        appdata.join("Code - Insiders").join("logs"),
        appdata.join("VSCodium").join("logs"),
    ];
    let existing: Vec<PathBuf> = log_roots.into_iter().filter(|p| p.is_dir()).collect();
    if existing.is_empty() {
        return AgentGroup {
            slug: "copilot",
            sigla: "COP",
            nome: "GitHub Copilot",
            plan: None,
            price: None,
            rings: vec![empty_ring("mo", "Month", "GitHub Copilot")],
        };
    }

    let tz = local_offset_secs();
    let mut req_ids: HashSet<String> = HashSet::new();

    for root in existing {
        let Ok(sessions) = fs::read_dir(&root) else { continue };
        for sess in sessions.flatten() {
            let sp = sess.path();
            if file_modified_unix(&sp).unwrap_or(0) < cutoff_mo {
                continue;
            }
            let Ok(wins) = fs::read_dir(&sp) else { continue };
            for win in wins.flatten() {
                let log_file = win
                    .path()
                    .join("exthost")
                    .join("GitHub.copilot-chat")
                    .join("GitHub Copilot Chat.log");
                if file_modified_unix(&log_file).unwrap_or(0) < cutoff_mo {
                    continue;
                }
                let Ok(f) = File::open(&log_file) else { continue };
                for line in BufReader::new(f).lines().map_while(Result::ok) {
                    if !line.contains("ccreq:") {
                        continue;
                    }
                    let Some(id) = extract_copilot_req_id(&line) else {
                        continue;
                    };
                    let Some(ts) = parse_local_log_unix(&line, tz) else {
                        continue;
                    };
                    if ts >= cutoff_mo {
                        req_ids.insert(id.to_string());
                    }
                }
            }
        }
    }

    let count = req_ids.len() as u64;
    let cap = COPILOT_MO_REF_REQS as u64;
    let rem = cap.saturating_sub(count);
    let frac = (count as f32 / COPILOT_MO_REF_REQS).clamp(0.0, 1.0);
    let pct = (frac * 100.0).round() as u32;
    AgentGroup {
        slug: "copilot",
        sigla: "COP",
        nome: "GitHub Copilot",
        plan: None,
        price: None,
        rings: vec![RingUso {
            label: "mo",
            title: "Month",
            fraction: Some(frac),
            pct_text: format!("{pct}%"),
            remaining_text: format_compact(rem),
            metric_text: format!("{count} / {cap} {}", tr("req.")),
            reset_text: None,
            detalhe: format!("GitHub Copilot (Month): {count} {} (~{pct}%)", tr("req.")),
        }],
    }
}

// ============================= 2. Codex (`5h` e `wk`) =============================

#[derive(Clone, Copy, Debug)]
struct CodexRateWindow {
    used_percent: f64,
    window_minutes: u64,
    resets_at: i64,
}

fn parse_codex_rate_window(obj: &str) -> Option<CodexRateWindow> {
    let used_percent = json_f64(obj, "used_percent")?;
    let window_minutes = json_u64(obj, "window_minutes").unwrap_or(0);
    let resets_at = json_u64(obj, "resets_at").unwrap_or(0) as i64;
    Some(CodexRateWindow { used_percent, window_minutes, resets_at })
}

fn read_codex_group(now: i64, want_5h: bool, want_wk: bool) -> AgentGroup {
    let make_empty = || {
        let mut rings = Vec::new();
        if want_5h {
            rings.push(empty_ring("5h", "5h", "Codex"));
        }
        if want_wk {
            rings.push(empty_ring("wk", "Week", "Codex"));
        }
        AgentGroup { slug: "codex", sigla: "CDX", nome: "Codex", plan: None, price: None, rings }
    };

    let Some(home) = user_profile() else { return make_empty() };
    let root = home.join(".codex");
    if !root.is_dir() {
        return make_empty();
    }

    let mut all_recent = Vec::new();
    collect_files_recursive(&root.join("sessions"), "jsonl", None, &mut all_recent);
    collect_files_recursive(&root.join("archived_sessions"), "jsonl", None, &mut all_recent);
    all_recent.sort_by(|a, b| b.1.cmp(&a.1));

    let mut best_rl_ts: i64 = -1;
    let mut primary_win: Option<CodexRateWindow> = None;
    let mut secondary_win: Option<CodexRateWindow> = None;
    let mut plan_name: Option<String> = None;

    for (path, _) in all_recent.iter().take(12) {
        let Ok(f) = File::open(path) else { continue };
        for line in BufReader::new(f).lines().map_while(Result::ok) {
            if !line.contains("\"rate_limits\"") || !line.contains("\"token_count\"") {
                continue;
            }
            let ts = json_str(&line, "timestamp").and_then(parse_iso8601_unix).unwrap_or(0);
            if ts < best_rl_ts {
                continue;
            }
            if let Some(rl) = json_obj(&line, "rate_limits") {
                let p = json_obj(rl, "primary").and_then(parse_codex_rate_window);
                let s = json_obj(rl, "secondary").and_then(parse_codex_rate_window);
                if p.is_some() || s.is_some() {
                    best_rl_ts = ts;
                    primary_win = p;
                    secondary_win = s;
                    if let Some(pt) = json_str(rl, "plan_type") {
                        plan_name = Some(match pt.to_ascii_lowercase().as_str() {
                            "free" => "ChatGPT Free".to_string(),
                            "go" => "ChatGPT Go".to_string(),
                            "plus" => "ChatGPT Plus".to_string(),
                            "pro" => "ChatGPT Pro".to_string(),
                            "team" => "ChatGPT Team".to_string(),
                            "enterprise" => "ChatGPT Enterprise".to_string(),
                            other => format!("ChatGPT {other}"),
                        });
                    }
                }
            }
        }
        if best_rl_ts > 0 {
            break;
        }
    }

    let cutoff_5h = now - SECS_5H;
    let cutoff_wk = now - SECS_WK;
    let min_cutoff = if want_wk { cutoff_wk } else { cutoff_5h };
    let mut tok_5h: u64 = 0;
    let mut tok_wk: u64 = 0;

    for (path, mtime) in &all_recent {
        if *mtime < min_cutoff {
            continue;
        }
        let Ok(f) = File::open(path) else { continue };
        for line in BufReader::new(f).lines().map_while(Result::ok) {
            if !line.contains("\"token_count\"") {
                continue;
            }
            let Some(ts) = json_str(&line, "timestamp").and_then(parse_iso8601_unix) else {
                continue;
            };
            if ts < min_cutoff {
                continue;
            }
            if let Some(last) = json_obj(&line, "last_token_usage") {
                let tok = json_u64(last, "total_tokens").unwrap_or_else(|| {
                    json_u64(last, "input_tokens").unwrap_or(0) + json_u64(last, "output_tokens").unwrap_or(0)
                });
                if tok > 0 {
                    if ts >= cutoff_wk {
                        tok_wk = tok_wk.saturating_add(tok);
                    }
                    if ts >= cutoff_5h {
                        tok_5h = tok_5h.saturating_add(tok);
                    }
                }
            }
        }
    }

    let build_ring = |label: &'static str, title: &'static str, win: Option<CodexRateWindow>, toks: u64| -> RingUso {
        if let Some(w) = win {
            let pct_f = if w.resets_at > 0 && now >= w.resets_at {
                0.0
            } else {
                w.used_percent.clamp(0.0, 100.0) as f32
            };
            let pct = pct_f.round() as u32;
            let rem_pct = 100u32.saturating_sub(pct);
            let reset = format_reset_in(w.resets_at, now).map(|r| format!("{} {r}", tr("reinicia em")));
            let mut det = format!("Codex ({title}): {pct}% · {} tokens", format_compact(toks));
            if let Some(ref rt) = reset {
                det.push_str(&format!(" · {rt}"));
            }
            return RingUso {
                label,
                title,
                fraction: Some((pct_f / 100.0).clamp(0.0, 1.0)),
                pct_text: format!("{pct}%"),
                remaining_text: format!("{rem_pct}%"),
                metric_text: format!("{} tokens", format_compact(toks)),
                reset_text: reset,
                detalhe: det,
            };
        }
        RingUso {
            label,
            title,
            fraction: Some(0.0),
            pct_text: "0%".to_string(),
            remaining_text: "100%".to_string(),
            metric_text: format!("{} tokens", format_compact(toks)),
            reset_text: None,
            detalhe: format!("Codex ({title}): {} tokens", format_compact(toks)),
        }
    };

    let win_5h = [primary_win, secondary_win]
        .into_iter()
        .flatten()
        .find(|w| w.window_minutes > 0 && w.window_minutes <= 360)
        .or(primary_win);
    let win_wk = [secondary_win, primary_win]
        .into_iter()
        .flatten()
        .find(|w| w.window_minutes >= 1440)
        .or(secondary_win);

    let mut rings = Vec::new();
    if want_5h {
        rings.push(build_ring("5h", "5h", win_5h, tok_5h));
    }
    if want_wk {
        rings.push(build_ring("wk", "Week", win_wk, tok_wk));
    }
    let price = plan_name.as_deref().and_then(format_plan_price);
    AgentGroup { slug: "codex", sigla: "CDX", nome: "Codex", plan: plan_name, price, rings }
}

// ============================= 3. Antigravity — Gemini nativo (`5h` e `wk`) =============================

fn http_post_loopback(port: u16, path: &str, csrf: &str, timeout_ms: u64) -> Option<String> {
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().ok()?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(timeout_ms.min(500))).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(timeout_ms)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnect-Protocol-Version: 1\r\nx-codeium-csrf-token: {csrf}\r\nConnection: close\r\n\r\n{{}}"
    );
    stream.write_all(req.as_bytes()).ok()?;
    let mut raw = Vec::new();
    let _ = stream.read_to_end(&mut raw);
    let text = String::from_utf8_lossy(&raw);
    let (head, body) = text.split_once("\r\n\r\n")?;
    let status = head.lines().next()?.split_whitespace().nth(1)?.parse::<u16>().ok()?;
    if !(200..300).contains(&status) {
        return None;
    }
    if head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        let mut decoded = String::new();
        let mut rest = body;
        while let Some((sz_line, after)) = rest.split_once("\r\n") {
            let sz = usize::from_str_radix(sz_line.split(';').next().unwrap_or("").trim(), 16).ok()?;
            if sz == 0 || after.len() < sz {
                break;
            }
            decoded.push_str(&after[..sz]);
            rest = after.get(sz + 2..).unwrap_or("");
        }
        return Some(decoded);
    }
    Some(body.to_string())
}

fn extract_gemini_bucket(body: &str, bucket_id: &str) -> Option<(f32, Option<i64>)> {
    let needle = format!("\"bucketId\":\"{bucket_id}\"");
    let idx = body.find(&needle)?;
    // Encontra o objeto `{...}` que contém este bucketId
    let start = body[..idx].rfind('{')?;
    let rest = &body[start..];
    let mut depth = 0i32;
    let mut in_str = false;
    let mut esc = false;
    let mut end = rest.len();
    for (i, ch) in rest.char_indices() {
        if in_str {
            if esc {
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    end = i + 1;
                    break;
                }
            }
            _ => {}
        }
    }
    let obj = &rest[..end];
    let rem = json_f64(obj, "remainingFraction")?;
    let used_pct = ((1.0 - rem) * 100.0).clamp(0.0, 100.0) as f32;
    let reset_ts = json_str(obj, "resetTime").and_then(parse_iso8601_unix);
    Some((used_pct, reset_ts))
}

fn fetch_antigravity_hub_quota(daemon_dir: &Path) -> Option<(Option<String>, Option<(f32, Option<i64>)>, Option<(f32, Option<i64>)>)> {
    if !daemon_dir.is_dir() {
        return None;
    }
    let mut hubs: Vec<(PathBuf, i64)> = fs::read_dir(daemon_dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let name = p.file_name()?.to_str()?;
            if name.starts_with("hub_") && name.ends_with(".json") {
                Some((p.clone(), file_modified_unix(&p).unwrap_or(0)))
            } else {
                None
            }
        })
        .collect();
    hubs.sort_by(|a, b| b.1.cmp(&a.1));

    let mut detected_plan: Option<String> = None;
    for (path, _) in hubs.into_iter().take(6) {
        let Ok(txt) = fs::read_to_string(&path) else { continue };
        let Some(port) = json_u64(&txt, "httpPort").and_then(|p| u16::try_from(p).ok()) else { continue };
        let Some(csrf) = json_str(&txt, "csrfToken") else { continue };
        let Some(status_body) = http_post_loopback(port, "/exa.language_server_pb.LanguageServerService/GetUserStatus", csrf, 500) else {
            continue;
        };
        let tier_obj = json_obj(&status_body, "userStatus").and_then(|u| json_obj(u, "userTier"));
        let plan = tier_obj.and_then(|t| {
            match json_str(t, "id").unwrap_or("") {
                "g1-pro-tier" => Some("Google AI Pro".to_string()),
                "g1-ultra-tier" => Some("Google AI Ultra".to_string()),
                "gcp-standard-tier" => Some("Gemini Code Assist Standard".to_string()),
                "gcp-enterprise-tier" => Some("Gemini Code Assist Enterprise".to_string()),
                _ => json_str(t, "name").map(|s| s.to_string()),
            }
        });
        detected_plan = detected_plan.or(plan.clone());
        if let Some(q_body) = http_post_loopback(port, "/exa.language_server_pb.LanguageServerService/RetrieveUserQuotaSummary", csrf, 2500) {
            let b5h = extract_gemini_bucket(&q_body, "gemini-5h");
            let bwk = extract_gemini_bucket(&q_body, "gemini-weekly");
            if b5h.is_some() || bwk.is_some() {
                return Some((plan.or(detected_plan), b5h, bwk));
            }
        }
    }
    detected_plan.map(|p| (Some(p), None, None))
}

fn read_antigravity_group(now: i64, want_5h: bool, want_wk: bool) -> AgentGroup {
    let make_empty = || {
        let mut rings = Vec::new();
        if want_5h {
            rings.push(empty_ring("5h", "5h", "Antigravity · Gemini"));
        }
        if want_wk {
            rings.push(empty_ring("wk", "Week", "Antigravity · Gemini"));
        }
        AgentGroup { slug: "antigravity", sigla: "AGY", nome: "Antigravity", plan: None, price: None, rings }
    };

    let Some(home) = user_profile() else { return make_empty() };
    let agy_root = home.join(".gemini").join("antigravity");
    let brain = agy_root.join("brain");
    if !brain.is_dir() {
        return make_empty();
    }

    let hub_quota = fetch_antigravity_hub_quota(&agy_root.join("daemon"));
    let plan = hub_quota.as_ref().and_then(|q| q.0.clone());
    let price = plan.as_deref().and_then(format_plan_price);
    let hub_5h = hub_quota.as_ref().and_then(|q| q.1);
    let hub_wk = hub_quota.as_ref().and_then(|q| q.2);

    let cutoff_5h = now - SECS_5H;
    let cutoff_wk = now - SECS_WK;
    let min_cutoff = if want_wk { cutoff_wk } else { cutoff_5h };

    let mut tok_5h: u64 = 0;
    let mut turns_5h: u64 = 0;
    let mut tok_wk: u64 = 0;
    let mut turns_wk: u64 = 0;

    if let Ok(rd) = fs::read_dir(&brain) {
        for entry in rd.flatten() {
            let p = entry.path().join(".system_generated").join("logs").join("transcript.jsonl");
            let Some(mtime) = file_modified_unix(&p) else {
                continue;
            };
            if mtime < min_cutoff {
                continue;
            }
            let Ok(f) = File::open(&p) else { continue };
            for line in BufReader::new(f).lines().map_while(Result::ok) {
                if !line.contains("\"input_tokens\"") && !line.contains("\"output_tokens\"") {
                    continue;
                }
                // Apenas modelos nativos Gemini (exclui modelos de terceiros)
                let Some(model) = json_str(&line, "model") else {
                    continue;
                };
                if !is_native_gemini_model(model) {
                    continue;
                }
                let Some(ts) = json_str(&line, "created_at").and_then(parse_iso8601_unix) else {
                    continue;
                };
                if ts < min_cutoff {
                    continue;
                }
                let tok = json_u64(&line, "input_tokens").unwrap_or(0)
                    + json_u64(&line, "cache_read_tokens").unwrap_or(0)
                    + json_u64(&line, "output_tokens").unwrap_or(0);
                if tok > 0 {
                    if ts >= cutoff_wk {
                        tok_wk = tok_wk.saturating_add(tok);
                        turns_wk += 1;
                    }
                    if ts >= cutoff_5h {
                        tok_5h = tok_5h.saturating_add(tok);
                        turns_5h += 1;
                    }
                }
            }
        }
    }

    let mut rings = Vec::new();
    if want_5h {
        let (frac, pct, rem_text, reset_text) = if let Some((used_pct, rst_ts)) = hub_5h {
            let p = used_pct.round() as u32;
            let rst = rst_ts.and_then(|ts| format_reset_in(ts, now)).map(|r| format!("{} {r}", tr("reinicia em")));
            ((used_pct / 100.0).clamp(0.0, 1.0), p, format!("{}%", 100u32.saturating_sub(p)), rst)
        } else {
            let cap = GEMINI_5H_REF_TOKENS as u64;
            let rem = cap.saturating_sub(tok_5h);
            let f = (tok_5h as f32 / GEMINI_5H_REF_TOKENS).clamp(0.0, 1.0);
            (f, (f * 100.0).round() as u32, format_compact(rem), None)
        };
        rings.push(RingUso {
            label: "5h",
            title: "5h",
            fraction: Some(frac),
            pct_text: format!("{pct}%"),
            remaining_text: rem_text,
            metric_text: format!("{} tokens · {turns_5h} {}", format_compact(tok_5h), tr("turnos")),
            reset_text,
            detalhe: format!(
                "Antigravity · Gemini (5h): {pct}% · {} tokens ({turns_5h} {})",
                format_compact(tok_5h),
                tr("turnos")
            ),
        });
    }
    if want_wk {
        let (frac, pct, rem_text, reset_text) = if let Some((used_pct, rst_ts)) = hub_wk {
            let p = used_pct.round() as u32;
            let rst = rst_ts.and_then(|ts| format_reset_in(ts, now)).map(|r| format!("{} {r}", tr("reinicia em")));
            ((used_pct / 100.0).clamp(0.0, 1.0), p, format!("{}%", 100u32.saturating_sub(p)), rst)
        } else {
            let cap = GEMINI_WK_REF_TOKENS as u64;
            let rem = cap.saturating_sub(tok_wk);
            let f = (tok_wk as f32 / GEMINI_WK_REF_TOKENS).clamp(0.0, 1.0);
            (f, (f * 100.0).round() as u32, format_compact(rem), None)
        };
        rings.push(RingUso {
            label: "wk",
            title: "Week",
            fraction: Some(frac),
            pct_text: format!("{pct}%"),
            remaining_text: rem_text,
            metric_text: format!("{} tokens · {turns_wk} {}", format_compact(tok_wk), tr("turnos")),
            reset_text,
            detalhe: format!(
                "Antigravity · Gemini (Week): {pct}% · {} tokens ({turns_wk} {})",
                format_compact(tok_wk),
                tr("turnos")
            ),
        });
    }
    AgentGroup { slug: "antigravity", sigla: "AGY", nome: "Antigravity", plan, price, rings }
}

// ============================= 4. Claude Code (`5h` e `wk`) =============================

fn read_claude_plan(claude_dir: &Path) -> Option<String> {
    let txt = fs::read_to_string(claude_dir.join(".credentials.json")).ok()?;
    let oauth = json_obj(&txt, "claudeAiOauth").unwrap_or(&txt);
    let sub = json_str(oauth, "subscriptionType")?.to_ascii_lowercase();
    let tier = json_str(oauth, "rateLimitTier").unwrap_or("").to_ascii_lowercase();
    let name = match sub.as_str() {
        "free" => "Claude Free",
        "pro" => "Claude Pro",
        "max" if tier.contains("20x") => "Claude Max 20x",
        "max" if tier.contains("5x") => "Claude Max 5x",
        "max" => "Claude Max",
        "team" => "Claude Team",
        _ => return None,
    };
    Some(name.to_string())
}

fn read_claude_group(now: i64, want_5h: bool, want_wk: bool) -> AgentGroup {
    let make_empty = || {
        let mut rings = Vec::new();
        if want_5h {
            rings.push(empty_ring("5h", "5h", "Claude Code"));
        }
        if want_wk {
            rings.push(empty_ring("wk", "Week", "Claude Code"));
        }
        AgentGroup { slug: "claude", sigla: "CLD", nome: "Claude Code", plan: None, price: None, rings }
    };

    let Some(home) = user_profile() else { return make_empty() };
    let claude_dir = home.join(".claude");
    let projects = claude_dir.join("projects");
    if !projects.is_dir() {
        return make_empty();
    }
    let plan = read_claude_plan(&claude_dir);
    let price = plan.as_deref().and_then(format_plan_price);

    let cutoff_5h = now - SECS_5H;
    let cutoff_wk = now - SECS_WK;
    let min_cutoff = if want_wk { cutoff_wk } else { cutoff_5h };

    let mut files = Vec::new();
    collect_files_recursive(&projects, "jsonl", Some(min_cutoff), &mut files);

    let mut by_msg_5h: HashMap<String, u64> = HashMap::new();
    let mut by_msg_wk: HashMap<String, u64> = HashMap::new();
    let mut anon_5h: (u64, u64) = (0, 0);
    let mut anon_wk: (u64, u64) = (0, 0);

    for (path, _) in files {
        let Ok(f) = File::open(&path) else { continue };
        for line in BufReader::new(f).lines().map_while(Result::ok) {
            if !line.contains("\"usage\"") {
                continue;
            }
            let Some(ts) = json_str(&line, "timestamp").and_then(parse_iso8601_unix) else {
                continue;
            };
            if ts < min_cutoff {
                continue;
            }
            let Some(usage) = json_obj(&line, "usage") else {
                continue;
            };
            let tok = json_u64(usage, "input_tokens").unwrap_or(0)
                + json_u64(usage, "cache_creation_input_tokens").unwrap_or(0)
                + json_u64(usage, "cache_read_input_tokens").unwrap_or(0)
                + json_u64(usage, "output_tokens").unwrap_or(0);
            if tok == 0 {
                continue;
            }
            let msg_id = json_obj(&line, "message")
                .and_then(|m| json_str(m, "id"))
                .filter(|id| !id.is_empty());

            if ts >= cutoff_wk {
                if let Some(id) = msg_id {
                    let e = by_msg_wk.entry(id.to_string()).or_insert(0);
                    if tok > *e {
                        *e = tok;
                    }
                } else {
                    anon_wk.0 = anon_wk.0.saturating_add(tok);
                    anon_wk.1 += 1;
                }
            }
            if ts >= cutoff_5h {
                if let Some(id) = msg_id {
                    let e = by_msg_5h.entry(id.to_string()).or_insert(0);
                    if tok > *e {
                        *e = tok;
                    }
                } else {
                    anon_5h.0 = anon_5h.0.saturating_add(tok);
                    anon_5h.1 += 1;
                }
            }
        }
    }

    let mut rings = Vec::new();
    if want_5h {
        let total = by_msg_5h.values().copied().fold(anon_5h.0, u64::saturating_add);
        let msgs = by_msg_5h.len() as u64 + anon_5h.1;
        let cap = CLAUDE_5H_REF_TOKENS as u64;
        let rem = cap.saturating_sub(total);
        let frac = (total as f32 / CLAUDE_5H_REF_TOKENS).clamp(0.0, 1.0);
        let pct = (frac * 100.0).round() as u32;
        rings.push(RingUso {
            label: "5h",
            title: "5h",
            fraction: Some(frac),
            pct_text: format!("{pct}%"),
            remaining_text: format_compact(rem),
            metric_text: format!("{} tokens · {msgs} {}", format_compact(total), tr("msgs")),
            reset_text: None,
            detalhe: format!(
                "Claude Code (5h): {} tokens ({msgs} {})",
                format_compact(total),
                tr("msgs")
            ),
        });
    }
    if want_wk {
        let total = by_msg_wk.values().copied().fold(anon_wk.0, u64::saturating_add);
        let msgs = by_msg_wk.len() as u64 + anon_wk.1;
        let cap = CLAUDE_WK_REF_TOKENS as u64;
        let rem = cap.saturating_sub(total);
        let frac = (total as f32 / CLAUDE_WK_REF_TOKENS).clamp(0.0, 1.0);
        let pct = (frac * 100.0).round() as u32;
        rings.push(RingUso {
            label: "wk",
            title: "Week",
            fraction: Some(frac),
            pct_text: format!("{pct}%"),
            remaining_text: format_compact(rem),
            metric_text: format!("{} tokens · {msgs} {}", format_compact(total), tr("msgs")),
            reset_text: None,
            detalhe: format!(
                "Claude Code (Week): {} tokens ({msgs} {})",
                format_compact(total),
                tr("msgs")
            ),
        });
    }
    AgentGroup { slug: "claude", sigla: "CLD", nome: "Claude Code", plan, price, rings }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_iso8601_and_local_timestamps() {
        assert_eq!(parse_iso8601_unix("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_iso8601_unix("2026-12-06T16:30:15.111Z"), Some(1796574615));
        assert_eq!(parse_iso8601_unix("2026-12-07T00:30:15+08:00"), Some(1796574615));
        assert_eq!(parse_local_log_unix("2026-12-07 00:30:15.269 [info] ccreq:abc.copilotmd", 8 * 3600), Some(1796574615));
    }

    #[test]
    fn test_native_gemini_filter() {
        assert!(is_native_gemini_model("gemini-4-neon-medium"));
        assert!(is_native_gemini_model("gemini-4-hydrogen-tiered-high"));
        assert!(is_native_gemini_model("models/gemini-2.5-pro"));
        assert!(!is_native_gemini_model("claude-opus-5-5"));
        assert!(!is_native_gemini_model("gpt-5.4"));
        assert!(!is_native_gemini_model(""));
    }

    #[test]
    fn test_collect_multi_window_smoke() {
        let all = BIT_COPILOT | BIT_CODEX | BIT_ANTIGRAVITY | BIT_CLAUDE;
        let snap = collect_snapshot(all);
        assert_eq!(snap.groups.len(), 4);
        assert_eq!(snap.groups[0].rings.len(), 1); // Copilot: Month only
        assert_eq!(snap.groups[1].rings.len(), 2); // Codex: 5h + Week
        assert_eq!(snap.groups[2].rings.len(), 2); // Antigravity: 5h + Week
        assert_eq!(snap.groups[3].rings.len(), 2); // Claude: 5h + Week
        for g in &snap.groups {
            for r in &g.rings {
                println!("[{}:{}] frac={:?} | {}", g.slug, r.title, r.fraction, r.detalhe);
            }
        }
    }
}
