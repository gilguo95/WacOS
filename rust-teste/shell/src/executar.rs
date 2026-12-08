//! A janela Executar do Windows (Win+R, "Type the name of a program, folder...") no visual do Mac. `executar_mac=1`
//! liga; desligada por padrão. Fica de fora no Leopard (desenho próprio).
//!
//! Nada de capturar o Win+R (o MR !42 do GitLab foi recusado por isso): a janela original do Windows (do Explorer, ou a
//! RunFileDlg de qualquer programa) abre como sempre, sai da tela e continua viva; o painel do Mac escreve o texto no
//! campo dela e aperta o OK. Quem roda o comando, guarda o histórico (RunMRU) e mostra os erros é o próprio Windows.
//! A interface do Shell nunca espera: o texto vai para a original por uma thread (SendMessageTimeout), e as sugestões
//! (histórico RunMRU e as pastas e arquivos do caminho digitado, com %VARIÁVEIS% e ~) e os ícones vêm de outra thread,
//! descartadas quando o texto já mudou. Um caminho de rede lento só atrasa as sugestões.
//! Ctrl+Shift+Enter abre como administrador (o Windows faz o mesmo na Executar dele).
#![allow(dead_code)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use comum::campo::TextField;
use comum::windows::core::*;
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::Graphics::Direct2D::*;
use comum::windows::Win32::Graphics::DirectWrite::*;
use comum::windows::Win32::Graphics::Dwm::*;
use comum::windows::Win32::Graphics::Gdi::*;
use comum::windows::Win32::System::Com::*;
use comum::windows::Win32::System::Registry::*;
use comum::windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use comum::windows::Win32::UI::Accessibility::*;
use comum::windows::Win32::UI::Controls::WM_MOUSELEAVE;
use comum::windows::Win32::UI::Input::KeyboardAndMouse::*;
use comum::windows::Win32::UI::Shell::*;
use comum::windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use comum::windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM};
use comum::windows::Win32::System::Diagnostics::Debug::MessageBeep;
use comum::windows::Win32::UI::WindowsAndMessaging::*;
use comum::*;

use crate::{alertas, anim, apps, backdrop, liquid, log, shell, ui};

const WM_EX_CHECK: u32 = WM_APP + 80;
const WM_EX_FRAME: u32 = WM_APP + 81;
const WM_EX_SUGS: u32 = WM_APP + 82;
const WM_EX_VIVA: u32 = WM_APP + 83;
const WM_EX_PROCURADO: u32 = WM_APP + 84;
const T_CARET: usize = 1;
const T_ESPERA: usize = 2;
const T_FORA: usize = 3;
const T_SUGS: usize = 4;
/// ids da janela Executar do Windows (shell32, RunFileDlg)
const ID_COMBO: i32 = 12298;
const ID_PROCURAR: i32 = 12288;
const MAX_SUGS: usize = 5;

const W: f32 = 460.0;
const H: f32 = 183.0;
const CAMPO_H: f32 = 34.0;
const LINHA: f32 = 22.0;
/// linhas que cabem nos 183 pt do painel
const LINHAS: usize = 5;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tipo {
    Historico,
    Pasta,
    Arquivo,
    Site,
}
pub struct Sug {
    /// o que vai para o campo (o caminho como foi digitado, com as %VARIÁVEIS%)
    pub texto: String,
    pub tipo: Tipo,
    pub img: Option<ui::Img>,
}

#[derive(Default)]
struct S {
    wnd: HWND,
    back: HWND,
    shadow: HWND,
    glass: bool,
    s: ui::GpuSurface,
    hook: HWINEVENTHOOK,
    /// a Executar do Windows, fora da tela, esperando o OK
    target: HWND,
    campo: TextField,
    sugs: Vec<Sug>,
    sugs_de: String,
    sel: i32,
    hover_linha: i32,
    hover: i32,
    press: i32,
    /// 0 = Procurar…, 1 = Cancelar, 2 = Abrir
    btn: [RectF; 3],
    open_at: f64,
    caret_on: bool,
    visivel: bool,
    /// texto mandado para a original; espera ela fechar (rodou) ou voltar a responder (o Windows mostrou um erro)
    esperando: bool,
    enviado_em: f64,
    procurando: bool,
    /// o que estava digitado quando o painel fechou sem rodar (volta no próximo Win+R)
    ultimo: String,
    arrastando: bool,
    /// saindo (anim::panel_out desde este instante); 0 = não
    fechando_em: f64,
    foto: bool,
}
static SS: Global<Option<S>> = Global::new(None);
fn g() -> &'static mut S {
    SS.get().get_or_insert_with(|| S { sel: -1, hover_linha: -1, hover: -1, press: -1, ..Default::default() })
}
static GERACAO: AtomicU64 = AtomicU64::new(0);
static RESULTADO: Mutex<Option<(u64, String, Vec<Sug>)>> = Mutex::new(None);

pub fn ligado() -> bool {
    shell::setting("executar_mac", "0") == "1" && !liquid::leopard()
}
fn tahoe() -> bool {
    liquid::on() && !liquid::golden()
}
fn golden() -> bool {
    liquid::golden()
}
fn sc() -> f32 {
    if g().foto {
        ui::foto_scale()
    } else {
        ui::scale(g().wnd)
    }
}
fn raio() -> f32 {
    if golden() {
        16.0
    } else if tahoe() {
        26.0
    } else {
        12.0
    }
}
fn raio_campo() -> f32 {
    if tahoe() {
        CAMPO_H / 2.0
    } else if golden() {
        9.0
    } else {
        6.0
    }
}
fn raio_linha() -> f32 {
    if tahoe() || golden() {
        8.0
    } else {
        5.0
    }
}

// ---------------------------------------------------------------- texto, caminhos e histórico (sem janela; testados)

/// %VARIÁVEIS%, ~ no começo e / viram o caminho do Windows
pub fn expandir(t: &str) -> String {
    let mut t = t.trim().to_string();
    if let Some(resto) = t.strip_prefix('~') {
        if resto.is_empty() || resto.starts_with(['\\', '/']) {
            t = format!("{}{resto}", std::env::var("USERPROFILE").unwrap_or_default());
        }
    }
    if !t.contains("://") {
        t = t.replace('/', "\\");
    }
    if !t.contains('%') {
        return t;
    }
    let src = wz(&t);
    let mut buf = vec![0u16; 4096];
    let n = unsafe { comum::windows::Win32::System::Environment::ExpandEnvironmentStringsW(pc(&src), Some(&mut buf)) };
    if n > 0 && (n as usize) <= buf.len() {
        from_w(&buf)
    } else {
        t
    }
}
/// o texto digitado separado em (pasta como foi digitada, começo do nome); None sem barra (só o histórico)
pub fn dividir(t: &str) -> Option<(String, String)> {
    if t.contains("://") {
        return None;
    }
    let c = t.rfind(['\\', '/'])?;
    Some((t[..=c].to_string(), t[c + 1..].to_string()))
}
/// a lista do RunMRU na ordem do MRUList ("cba" = c, b, a); cada valor termina em "\1"
pub fn ordem_mru(lista: &str, valor: impl Fn(char) -> Option<String>) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for c in lista.chars() {
        if let Some(s) = valor(c) {
            let s = s.strip_suffix("\\1").unwrap_or(&s).to_string();
            if !s.is_empty() && !v.iter().any(|x| x.eq_ignore_ascii_case(&s)) {
                v.push(s);
            }
        }
    }
    v
}
fn reg_texto(k: HKEY, nome: &str) -> Option<String> {
    let n = wz(nome);
    let mut buf = vec![0u16; 2048];
    let mut tam = (buf.len() * 2) as u32;
    let mut tipo = REG_VALUE_TYPE::default();
    unsafe {
        if RegQueryValueExW(k, pc(&n), None, Some(&mut tipo), Some(buf.as_mut_ptr() as *mut u8), Some(&mut tam)).is_err() || (tipo != REG_SZ && tipo != REG_EXPAND_SZ) {
            return None;
        }
    }
    buf.truncate(tam as usize / 2);
    Some(from_w(&buf))
}
/// o histórico da Executar do Windows (HKCU\...\Explorer\RunMRU), o mais recente primeiro
pub fn historico() -> Vec<String> {
    let mut k = HKEY::default();
    let sub = wz("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\RunMRU");
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, pc(&sub), 0, KEY_READ, &mut k).is_err() {
            return Vec::new();
        }
    }
    let lista = reg_texto(k, "MRUList").unwrap_or_default();
    let v = ordem_mru(&lista, |c| reg_texto(k, &c.to_string()));
    unsafe {
        let _ = RegCloseKey(k);
    }
    v
}
fn e_site(t: &str) -> bool {
    let l = t.trim().to_lowercase();
    l.contains("://") || l.starts_with("www.") || l.starts_with("mailto:")
}
/// o programa e os argumentos de uma linha da Executar: entre aspas, ou o maior começo que existe como arquivo/pasta,
/// ou a primeira palavra
pub fn separar_comando(t: &str, existe: impl Fn(&str) -> bool) -> (String, String) {
    let t = t.trim();
    if let Some(r) = t.strip_prefix('"') {
        if let Some(f) = r.find('"') {
            return (r[..f].to_string(), r[f + 1..].trim().to_string());
        }
        return (r.to_string(), String::new());
    }
    if existe(t) {
        return (t.to_string(), String::new());
    }
    let espacos: Vec<usize> = t.match_indices(' ').map(|(i, _)| i).collect();
    for &i in espacos.iter().rev() {
        if existe(&t[..i]) {
            return (t[..i].to_string(), t[i + 1..].trim().to_string());
        }
    }
    match t.split_once(' ') {
        Some((a, b)) => (a.to_string(), b.trim().to_string()),
        None => (t.to_string(), String::new()),
    }
}
/// os itens de uma pasta que começam com `pre` (sem os ocultos): pastas primeiro, depois arquivos, em ordem de nome
pub fn itens_da_pasta(dir_real: &str, pre: &str, max: usize) -> Vec<(String, bool)> {
    let pre = pre.to_lowercase();
    let mut dir = dir_real.to_string();
    if dir.len() == 2 && dir.ends_with(':') {
        dir.push('\\');
    }
    let Ok(rd) = std::fs::read_dir(&dir) else { return Vec::new() };
    let mut v: Vec<(String, bool)> = Vec::new();
    for e in rd.flatten() {
        let nome = e.file_name().to_string_lossy().to_string();
        if !nome.to_lowercase().starts_with(&pre) {
            continue;
        }
        let Ok(md) = e.metadata() else { continue };
        use std::os::windows::fs::MetadataExt;
        if md.file_attributes() & (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0) != 0 {
            continue;
        }
        v.push((nome, md.is_dir()));
        if v.len() > 400 {
            break; // pasta enorme: o bastante para escolher
        }
    }
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
    v.truncate(max);
    v
}
/// as sugestões para o texto digitado: o histórico que começa com ele (vazio: o histórico todo) e, com uma barra no
/// texto, os itens daquela pasta. Sem ícones (vêm depois).
pub fn sugestoes(t: &str, hist: &[String]) -> Vec<(String, Tipo)> {
    let mut v: Vec<(String, Tipo)> = Vec::new();
    let tl = t.trim_start().to_lowercase();
    for h in hist {
        if v.len() >= MAX_SUGS {
            break;
        }
        let hl = h.to_lowercase();
        if hl.starts_with(&tl) && hl != tl {
            v.push((h.clone(), if e_site(h) { Tipo::Site } else { Tipo::Historico }));
        }
    }
    if let Some((dir, pre)) = dividir(t.trim_start()) {
        let real = expandir(&dir);
        let cabe = MAX_SUGS.saturating_sub(v.len().min(2)); // o caminho manda: no máximo 2 do histórico antes dele
        v.truncate(MAX_SUGS - cabe);
        for (nome, pasta) in itens_da_pasta(&real, &pre, cabe) {
            let texto = format!("{dir}{nome}");
            if v.iter().any(|x| x.0.eq_ignore_ascii_case(&texto)) {
                continue;
            }
            v.push((texto, if pasta { Tipo::Pasta } else { Tipo::Arquivo }));
        }
    }
    v
}
/// o caminho de verdade de uma sugestão do histórico (o programa da linha), para o ícone
fn caminho_do_programa(t: &str) -> Option<String> {
    let (prog, _) = separar_comando(t, |c| std::path::Path::new(&expandir(c)).exists());
    let p = expandir(&prog);
    if std::path::Path::new(&p).exists() {
        return Some(p);
    }
    let mut buf = vec![0u16; 1024];
    let n = unsafe { comum::windows::Win32::Storage::FileSystem::SearchPathW(PCWSTR::null(), pc(&wz(&p)), w!(".exe"), Some(&mut buf), None) };
    if n > 0 && (n as usize) < buf.len() {
        return Some(from_w(&buf));
    }
    // App Paths (o Windows acha "chrome", "excel"... por aqui)
    let nome = if p.to_lowercase().ends_with(".exe") { p.clone() } else { format!("{p}.exe") };
    for raiz in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let mut k = HKEY::default();
        let sub = wz(&format!("Software\\Microsoft\\Windows\\CurrentVersion\\App Paths\\{nome}"));
        unsafe {
            if RegOpenKeyExW(raiz, pc(&sub), 0, KEY_READ, &mut k).is_ok() {
                let v = reg_texto(k, "");
                let _ = RegCloseKey(k);
                if let Some(v) = v {
                    let v = expandir(v.trim_matches('"'));
                    if std::path::Path::new(&v).exists() {
                        return Some(v);
                    }
                }
            }
        }
    }
    None
}

// ---------------------------------------------------------------- thread das sugestões

/// pede as sugestões de `t` (a resposta chega em WM_EX_SUGS; uma resposta velha é jogada fora)
fn pedir(t: String) {
    let gen = GERACAO.fetch_add(1, Ordering::SeqCst) + 1;
    let wnd = g().wnd.0 as isize;
    let foto = g().foto;
    let trabalho = move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let hist = historico();
        let lista = sugestoes(&t, &hist);
        let mut out: Vec<Sug> = Vec::new();
        for (texto, tipo) in lista {
            if GERACAO.load(Ordering::SeqCst) != gen {
                return; // já digitou outra coisa
            }
            let alvo = match tipo {
                Tipo::Pasta | Tipo::Arquivo => Some(expandir(&texto)),
                Tipo::Historico => caminho_do_programa(&texto),
                Tipo::Site => None,
            };
            let img = alvo.and_then(|p| ui::shell_image(&p, 32, true));
            out.push(Sug { texto, tipo, img });
        }
        *RESULTADO.lock().unwrap() = Some((gen, t, out));
        if !foto {
            unsafe {
                let _ = PostMessageW(HWND(wnd as *mut _), WM_EX_SUGS, WPARAM(gen as usize), LPARAM(0));
            }
        }
        unsafe { CoUninitialize() };
    };
    if foto {
        trabalho();
        recebe(gen);
    } else {
        std::thread::spawn(trabalho);
    }
}
fn recebe(gen: u64) {
    let Some((g_, t, v)) = RESULTADO.lock().unwrap().take() else { return };
    if g_ != gen || g_ != GERACAO.load(Ordering::SeqCst) {
        return;
    }
    let st = g();
    st.sugs = v;
    st.sugs_de = t;
    st.sel = st.sel.min(st.sugs.len() as i32 - 1);
    st.hover_linha = -1;
    redimensiona();
}

// ---------------------------------------------------------------- medidas e desenho

fn altura_lista() -> f32 {
    0.0
}
/// o "Ir para a Pasta" do Mac (guia macOS27 MEDIDAS: 460 × 183 pt, campo de 34, linhas de 22, pílula de canto 11)
fn painel_h() -> f32 {
    H
}
fn campo_rect() -> RectF {
    rf(18.0, 0.0, W - 76.0, CAMPO_H)
}
fn linha_rect(i: usize) -> RectF {
    let y = 68.0 + i as f32 * LINHA;
    rf(10.0, y, W - 10.0, y + LINHA)
}
/// os dois botões redondos do campo: Procurar… (pasta) e o × (limpa; vazio, fecha)
fn pos_botoes(_h: f32) {
    let st = g();
    st.btn[0] = rf(W - 66.0, 7.0, W - 46.0, 27.0);
    st.btn[1] = rf(W - 34.0, 7.0, W - 14.0, 27.0);
    st.btn[2] = rf(0.0, 0.0, 0.0, 0.0);
}
fn fmt(size: f32, wt: DWRITE_FONT_WEIGHT, a: DWRITE_TEXT_ALIGNMENT) -> IDWriteTextFormat {
    let tf = ui::format(size, wt, false, a);
    unsafe {
        let _ = comum::cjk::quebrar(&tf, DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = tf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        if let Ok(f) = ui::dw().CreateEllipsisTrimmingSign(&tf) {
            let t = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
            let _ = tf.SetTrimming(&t, &f);
        }
    }
    tf
}
fn tinta() -> (Cor, f32) {
    let dark = ui::dark();
    // como os alertas (alertas::tint): o material do Mac apaga o que está atrás; Piece::piso segura esta opacidade
    // mesmo com a transparência no mínimo nos Ajustes. No Sequoia o "Ir para a Pasta" é quase sólido
    if golden() {
        (if dark { col(0.15, 0.15, 0.16, 0.88) } else { col(0.97, 0.96, 0.95, 0.86) }, 30.0)
    } else if tahoe() {
        (if dark { col(0.15, 0.15, 0.16, 0.88) } else { col(0.97, 0.97, 0.98, 0.86) }, 30.0)
    } else {
        (if dark { col(0.17, 0.17, 0.18, 0.96) } else { col(0.98, 0.98, 0.98, 0.96) }, 30.0)
    }
}
unsafe fn txt(dc: &ID2D1DeviceContext, br: &ID2D1SolidColorBrush, t: &str, tf: &IDWriteTextFormat, r: RectF) {
    dc.DrawText(&w(t), tf, &r, br, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
}
unsafe fn icone_simbolo(dc: &ID2D1DeviceContext, br: &ID2D1SolidColorBrush, nome: &str, r: RectF, c: Cor) {
    br.SetColor(&c);
    let rt: ID2D1RenderTarget = dc.cast().unwrap();
    if !simbolo::draw(&rt, nome, r, &br.cast().unwrap()) {
        dc.FillEllipse(&ell(pt((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0), 3.0, 3.0), br);
    }
}
/// largura de um texto na fonte (para o completar em cinza e as partes do caminho)
fn largura(t: &str, tf: &IDWriteTextFormat) -> f32 {
    unsafe {
        ui::dw().CreateTextLayout(&w(t), tf, 10000.0, 40.0).ok().and_then(|l| {
            let mut m = DWRITE_TEXT_METRICS::default();
            l.GetMetrics(&mut m).ok().map(|_| m.widthIncludingTrailingWhitespace)
        })
    }
    .unwrap_or(0.0)
}
/// as partes que a linha mostra: um caminho vira as três últimas pastas separadas por "›" (como o Mac); um comando
/// fica inteiro. A última parte leva o começo digitado em negrito
pub fn partes(sug: &str, digitado: &str) -> (Vec<String>, usize) {
    let pre = digitado.rsplit(['\\', '/']).next().unwrap_or("").chars().count();
    if sug.contains('\\') && !sug.contains("://") {
        let mut v: Vec<String> = sug.split('\\').filter(|x| !x.is_empty()).map(|x| x.to_string()).collect();
        if v.len() > 3 {
            v.drain(..v.len() - 3);
        }
        return (v, if digitado.contains(['\\', '/']) { pre } else { digitado.chars().count() });
    }
    (vec![sug.to_string()], digitado.chars().count())
}
unsafe fn desenha(dc: &ID2D1DeviceContext, br: &ID2D1SolidColorBrush, _h: f32) {
    let st = g();
    let dark = ui::dark();
    let texto = if dark { col(1.0, 1.0, 1.0, 0.92) } else { col(0.0, 0.0, 0.0, 0.86) };
    let fraco = if dark { col(1.0, 1.0, 1.0, 0.45) } else { col(0.0, 0.0, 0.0, 0.38) };
    let acc = ui::accent();
    let rt: ID2D1RenderTarget = dc.cast().unwrap();
    // o campo (sem caixa, como no Mac) e a linha fina embaixo dele
    let tfc = fmt(17.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING);
    let dentro = campo_rect();
    if st.campo.is_empty() {
        br.SetColor(&fraco);
        txt(dc, br, &tr("Programa, pasta, documento ou endereço"), &tfc, dentro);
    }
    if let (Ok(sel), Ok(tb), Ok(cb)) = (dc.CreateSolidColorBrush(&col(acc.r, acc.g, acc.b, 0.30), None), dc.CreateSolidColorBrush(&texto, None), dc.CreateSolidColorBrush(&acc, None)) {
        let (sel, tb, cb): (ID2D1Brush, ID2D1Brush, ID2D1Brush) = (sel.cast().unwrap(), tb.cast().unwrap(), cb.cast().unwrap());
        let caret = st.caret_on || st.foto;
        st.campo.draw(&rt, ui::dw(), &tfc, dentro, &tb, &sel, &cb, caret, false);
    }
    // o completar em cinza: o resto da primeira sugestão depois do que foi digitado (cursor no fim, sem seleção)
    let digitado = st.campo.string();
    let n = st.campo.text.len() as i32;
    if !digitado.is_empty() && st.campo.caret == n && st.campo.anchor == n {
        if let Some(s0) = st.sugs.first() {
            let (dl, sl) = (digitado.to_lowercase(), s0.texto.to_lowercase());
            if sl.starts_with(&dl) && s0.texto.len() > digitado.len() && s0.texto.is_char_boundary(digitado.len()) {
                let x = dentro.left + st.campo.last_offset + largura(&digitado, &tfc);
                br.SetColor(&fraco);
                dc.PushAxisAlignedClip(&dentro, D2D1_ANTIALIAS_MODE_ALIASED);
                txt(dc, br, &s0.texto[digitado.len()..], &tfc, rf(x, dentro.top, dentro.right + 400.0, dentro.bottom));
                dc.PopAxisAlignedClip();
            }
        }
    }
    br.SetColor(&if dark { col(1.0, 1.0, 1.0, 0.10) } else { col(0.0, 0.0, 0.0, 0.10) });
    dc.FillRectangle(&rf(0.0, CAMPO_H, W, CAMPO_H + 1.0), br);
    // Procurar… (pasta) e o × num círculo cinza, à direita do campo
    pos_botoes(0.0);
    for i in 0..2 {
        let r = st.btn[i];
        let c = pt((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
        let hv = st.hover == i as i32;
        if i == 1 {
            br.SetColor(&if dark { col(1.0, 1.0, 1.0, if hv { 0.62 } else { 0.45 }) } else { col(0.0, 0.0, 0.0, if hv { 0.62 } else { 0.45 }) });
            dc.FillEllipse(&ell(c, 7.5, 7.5), br);
            br.SetColor(&if dark { col(0.17, 0.17, 0.18, 1.0) } else { col(1.0, 1.0, 1.0, 1.0) });
            draw_strokes(dc, br, &[(pt(c.x - 3.0, c.y - 3.0), pt(c.x + 3.0, c.y + 3.0)), (pt(c.x - 3.0, c.y + 3.0), pt(c.x + 3.0, c.y - 3.0))], 1.5, None);
        } else {
            if hv {
                br.SetColor(&if dark { col(1.0, 1.0, 1.0, 0.10) } else { col(0.0, 0.0, 0.0, 0.07) });
                dc.FillEllipse(&ell(c, 11.0, 11.0), br);
            }
            icone_simbolo(dc, br, "folder", rf(c.x - 8.0, c.y - 7.0, c.x + 8.0, c.y + 7.0), if dark { col(1.0, 1.0, 1.0, 0.60) } else { col(0.0, 0.0, 0.0, 0.50) });
        }
    }
    if st.sugs.is_empty() {
        return;
    }
    // "Abrir:" (o "Go to:" do Mac) e as linhas
    br.SetColor(&fraco);
    let cab = if st.campo.is_empty() { tr("Recentes:") } else { tr("Abrir:") };
    txt(dc, br, &cab, &fmt(13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING), rf(18.0, 46.0, W - 18.0, 66.0));
    let (tfr, tfb) = (fmt(15.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING), fmt(15.0, DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING));
    let digitado_l = if st.campo.is_empty() { String::new() } else { digitado.clone() };
    for i in 0..st.sugs.len().min(LINHAS) {
        let r = linha_rect(i);
        let on = st.sel == i as i32;
        if on {
            br.SetColor(&acc);
            dc.FillRoundedRectangle(&rr(r, LINHA / 2.0, LINHA / 2.0), br);
        } else if st.hover_linha == i as i32 {
            br.SetColor(&if dark { col(1.0, 1.0, 1.0, 0.08) } else { col(0.0, 0.0, 0.0, 0.06) });
            dc.FillRoundedRectangle(&rr(r, LINHA / 2.0, LINHA / 2.0), br);
        }
        let cor = if on { col(1.0, 1.0, 1.0, 1.0) } else { texto };
        let s_ = &st.sugs[i];
        // o ícone pequeno (o do programa, da pasta ou do arquivo), como as linhas do Spotlight
        let ir = rf(r.left + 8.0, r.top + 3.0, r.left + 24.0, r.top + 19.0);
        let mut desenhou = false;
        if let Some(img) = &s_.img {
            if let Some(b) = ui::bitmap(&rt, img.w, img.h, &img.px) {
                dc.DrawBitmap(&b, Some(&ir), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
                desenhou = true;
            }
        }
        if !desenhou {
            let nome = match s_.tipo {
                Tipo::Site => "globe",
                Tipo::Pasta => "folder",
                _ => "clock.arrow.trianglehead.counterclockwise.rotate.90",
            };
            icone_simbolo(dc, br, nome, inflate(ir, -1.0), if on { cor } else { fraco });
        }
        let (ps, pre) = partes(&s_.texto, &digitado_l);
        let mut x = r.left + 32.0;
        dc.PushAxisAlignedClip(&rf(r.left, r.top, r.right - 8.0, r.bottom), D2D1_ANTIALIAS_MODE_ALIASED);
        br.SetColor(&cor);
        for (k, p) in ps.iter().enumerate() {
            let ultima = k + 1 == ps.len();
            let corte = if ultima && pre > 0 { p.char_indices().nth(pre).map(|(b, _)| b).unwrap_or(p.len()) } else { 0 };
            if corte > 0 {
                txt(dc, br, &p[..corte], &tfb, rf(x, r.top, x + 2000.0, r.bottom));
                x += largura(&p[..corte], &tfb);
            }
            txt(dc, br, &p[corte..], &tfr, rf(x, r.top, x + 2000.0, r.bottom));
            x += largura(&p[corte..], &tfr);
            if !ultima {
                br.SetColor(&if on { col(1.0, 1.0, 1.0, 0.8) } else { fraco });
                txt(dc, br, "›", &tfr, rf(x + 6.0, r.top, x + 30.0, r.bottom));
                x += 6.0 + largura("›", &tfr) + 6.0;
                br.SetColor(&cor);
            }
        }
        dc.PopAxisAlignedClip();
    }
}
fn paint() {
    let st = g();
    let k = sc();
    let h = painel_h();
    let (wpx, hpx) = ((W * k).round() as i32, (h * k).round() as i32);
    let r_ = raio();
    let Some(dc) = ui::gpu_begin(&mut st.s, wpx, hpx, k) else { return };
    unsafe {
        if let Ok(br) = dc.CreateSolidColorBrush(&col(0.0, 0.0, 0.0, 1.0), None) {
            let rt: ID2D1RenderTarget = dc.cast().unwrap();
            if st.foto {
                backdrop::foto_vidro_piso(&dc, rf(0.0, 0.0, W, h), r_, tinta().0);
            }
            if !backdrop::liquid() || !backdrop::real() {
                if liquid::on() {
                    liquid::rim0(&rt, rf(0.0, 0.0, W, h), r_, ui::dark());
                } else {
                    br.SetColor(&if ui::dark() { col(1.0, 1.0, 1.0, 0.14) } else { col(0.0, 0.0, 0.0, 0.12) });
                    dc.DrawRoundedRectangle(&rr(rf(0.5, 0.5, W - 0.5, h - 0.5), r_ - 0.5, r_ - 0.5), &br, 1.0, None);
                }
            }
            desenha(&dc, &br, h);
        }
    }
    ui::gpu_end(&mut st.s);
    if st.foto {
        return;
    }
    let (tn, frost) = tinta();
    if st.glass {
        backdrop::set_pieces(st.back, wpx as f32, hpx as f32, &[backdrop::Piece { r: rf(0.0, 0.0, wpx as f32, hpx as f32), radius: r_ * k, piso: tn.a, ..Default::default() }], tn, frost);
    }
    let mo = anim::panel_in(anim::now() - st.open_at);
    ui::gpu_motion(&st.s, mo.scale, wpx as f32 / 2.0, hpx as f32 / 2.0, mo.fade);
    if st.glass {
        backdrop::fade(st.back, mo.fade, mo.scale, wpx as f32 / 2.0, hpx as f32 / 2.0);
    }
}
/// a altura muda com a lista: o painel cresce para baixo, com o topo no lugar
fn redimensiona() {
    let st = g();
    if st.foto {
        paint();
        return;
    }
    if !st.visivel {
        return;
    }
    unsafe {
        let k = sc();
        let mut r = RECT::default();
        let _ = GetWindowRect(st.wnd, &mut r);
        let (wpx, hpx) = ((W * k).round() as i32, (painel_h() * k).round() as i32);
        if r.bottom - r.top != hpx {
            let _ = SetWindowPos(st.wnd, None, r.left, r.top, wpx, hpx, SWP_NOACTIVATE | SWP_NOZORDER);
            let _ = SetWindowPos(st.back, st.wnd, r.left, r.top, wpx, hpx, SWP_NOACTIVATE);
            alertas::sombra(&mut st.shadow, st.back, r.left, r.top, wpx, hpx, k, raio());
        }
    }
    paint();
}

// ---------------------------------------------------------------- a janela do Windows

fn classe(h: HWND) -> String {
    shell::class_name(h)
}
/// é a Executar do Windows? (ids de shell32, sem depender do idioma)
fn e_executar(h: HWND) -> bool {
    unsafe {
        if classe(h) != "#32770" {
            return false;
        }
        let combo = GetDlgItem(h, ID_COMBO).unwrap_or_default();
        !combo.0.is_null() && classe(combo).eq_ignore_ascii_case("ComboBox") && !GetDlgItem(h, ID_PROCURAR).unwrap_or_default().0.is_null() && !GetDlgItem(h, IDOK.0).unwrap_or_default().0.is_null() && !GetDlgItem(h, IDCANCEL.0).unwrap_or_default().0.is_null()
    }
}
fn guarda_lugar(dlg: HWND, wr: &RECT) {
    // as mesmas marcas do alerta: um Shell que caiu devolve a janela à tela quando abre de novo (alertas::volta_cb)
    unsafe {
        let _ = SetPropW(dlg, w!("ShellAlertaX"), HANDLE((wr.left + 40000) as isize as *mut _));
        let _ = SetPropW(dlg, w!("ShellAlertaY"), HANDLE((wr.top + 40000) as isize as *mut _));
    }
}
fn devolve_original(dlg: HWND) {
    unsafe {
        let (x, y) = (GetPropW(dlg, w!("ShellAlertaX")), GetPropW(dlg, w!("ShellAlertaY")));
        if !x.is_invalid() && !y.is_invalid() {
            let _ = SetWindowPos(dlg, HWND_TOP, x.0 as isize as i32 - 40000, y.0 as isize as i32 - 40000, 0, 0, SWP_NOSIZE | SWP_ASYNCWINDOWPOS);
        }
    }
}
fn take(dlg: HWND) {
    let st = g();
    if !ligado() || !e_executar(dlg) {
        return;
    }
    unsafe {
        if !st.target.0.is_null() && IsWindow(st.target).as_bool() && st.target != dlg {
            devolve_original(dlg); // já há uma no painel: a segunda fica a do Windows (de volta à tela)
            return;
        }
        let mut wr = RECT::default();
        let _ = GetWindowRect(dlg, &mut wr);
        if wr.left > -30000 {
            guarda_lugar(dlg, &wr);
        }
        if SetWindowPos(dlg, None, -32000, -32000, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS).is_err() {
            return; // elevada: não deixa mexer, fica a do Windows
        }
    }
    st.target = dlg;
    st.esperando = false;
    // como o Windows: o último comando (ou o que ficou digitado), todo selecionado
    let inicial = if !st.ultimo.is_empty() { st.ultimo.clone() } else { historico().into_iter().next().unwrap_or_default() };
    st.campo.set_text(&inicial, true);
    st.sel = -1;
    st.sugs.clear();
    show();
    pedir(String::new());
    log!("executar: Executar do Windows no painel do Mac");
}
fn show() {
    let st = g();
    unsafe {
        let mut c = POINT::default();
        let _ = GetCursorPos(&mut c);
        let mon = MonitorFromPoint(c, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let k = ui::scale_mon(mon);
        let (wpx, hpx) = ((W * k).round() as i32, (painel_h() * k).round() as i32);
        let x = (mi.rcWork.left + mi.rcWork.right) / 2 - wpx / 2;
        let y = mi.rcWork.top + ((mi.rcWork.bottom - mi.rcWork.top) as f32 * 0.22) as i32;
        let _ = SetWindowPos(st.wnd, HWND_TOPMOST, x, y, wpx, hpx, SWP_NOACTIVATE);
        let _ = SetWindowPos(st.back, st.wnd, x, y, wpx, hpx, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        alertas::sombra(&mut st.shadow, st.back, x, y, wpx, hpx, k, raio());
        st.visivel = true;
        st.fechando_em = 0.0;
        st.open_at = anim::now();
        st.hover = -1;
        st.press = -1;
        st.caret_on = true;
        paint();
        let _ = ShowWindow(st.wnd, SW_SHOW);
        ui::frame_clock(st.wnd, WM_EX_FRAME, true);
        frente();
        SetTimer(st.wnd, T_CARET, 530, None);
    }
}
fn frente() {
    let st = g();
    unsafe {
        let fg = GetForegroundWindow();
        let ft = if fg.0.is_null() { 0 } else { GetWindowThreadProcessId(fg, None) };
        let me = GetCurrentThreadId();
        let att = ft != 0 && ft != me && AttachThreadInput(me, ft, true).as_bool();
        let _ = SetForegroundWindow(st.wnd);
        let _ = SetFocus(st.wnd);
        if att {
            let _ = AttachThreadInput(me, ft, false);
        }
        // a Executar veio sem o foco (aberta por outro programa, ou o Windows recusou): sem isto o painel ficava na
        // tela sem o teclado, e o que se digitava ia para a janela de trás
        if GetForegroundWindow() != st.wnd {
            shell::libera_frente();
            let _ = SetForegroundWindow(st.wnd);
            let _ = SetFocus(st.wnd);
            log!("executar: o painel pediu o foco de novo ({})", if GetForegroundWindow() == st.wnd { "ok" } else { "recusado" });
        }
    }
}
/// sai com a curva do sistema (anim::panel_out: some e encolhe um pouco), como os painéis do Mac; a sombra some junto
fn esconde() {
    let st = g();
    st.visivel = false;
    unsafe {
        let _ = KillTimer(st.wnd, T_CARET);
        let _ = KillTimer(st.wnd, T_FORA);
        if !st.shadow.0.is_null() {
            let _ = ShowWindow(st.shadow, SW_HIDE);
        }
    }
    if st.foto || !unsafe { IsWindowVisible(st.wnd).as_bool() } {
        some_ja();
        return;
    }
    st.fechando_em = anim::now();
    ui::frame_clock(st.wnd, WM_EX_FRAME, true);
}
fn some_ja() {
    let st = g();
    st.fechando_em = 0.0;
    unsafe {
        let _ = ShowWindow(st.wnd, SW_HIDE);
        let _ = ShowWindow(st.back, SW_HIDE);
    }
    ui::frame_clock(st.wnd, WM_EX_FRAME, false);
}
/// fecha sem rodar (Cancelar, Esc, clicar fora): a original recebe o Cancelar
fn cancelar() {
    let st = g();
    st.ultimo = st.campo.string();
    let t = st.target;
    esconde();
    st.target = HWND::default();
    st.esperando = false;
    unsafe {
        let _ = KillTimer(st.wnd, T_ESPERA);
        if !t.0.is_null() && IsWindow(t).as_bool() {
            let _ = PostMessageW(t, WM_COMMAND, WPARAM(IDCANCEL.0 as usize), LPARAM(0));
        }
    }
}
fn texto_escolhido() -> String {
    let st = g();
    if st.sel >= 0 && (st.sel as usize) < st.sugs.len() {
        st.sugs[st.sel as usize].texto.clone()
    } else {
        st.campo.string()
    }
}
/// roda: o texto vai para o campo da original e o OK é apertado nela (numa thread: a original pode estar ocupada)
fn aceitar(admin: bool) {
    let st = g();
    let texto = texto_escolhido().trim().to_string();
    if texto.is_empty() {
        unsafe {
            let _ = MessageBeep(MB_ICONWARNING);
        }
        return;
    }
    st.ultimo.clear();
    let t = st.target.0 as isize;
    if admin {
        // como administrador: o Windows abre o UAC; a original fecha sem rodar
        esconde();
        st.target = HWND::default();
        let alvo = texto.clone();
        std::thread::spawn(move || roda_como_admin(&alvo));
        unsafe {
            if t != 0 {
                let _ = PostMessageW(HWND(t as *mut _), WM_COMMAND, WPARAM(IDCANCEL.0 as usize), LPARAM(0));
            }
        }
        log!("executar: como administrador");
        return;
    }
    esconde();
    st.esperando = true;
    st.enviado_em = anim::now();
    unsafe {
        SetTimer(st.wnd, T_ESPERA, 400, None);
    }
    std::thread::spawn(move || unsafe {
        let dlg = HWND(t as *mut _);
        let combo = GetDlgItem(dlg, ID_COMBO).unwrap_or_default();
        let edit = FindWindowExW(combo, None, w!("Edit"), PCWSTR::null()).unwrap_or(combo);
        let wt = wz(&texto);
        let mut r = 0usize;
        let ok = SendMessageTimeoutW(edit, WM_SETTEXT, WPARAM(0), LPARAM(wt.as_ptr() as isize), SMTO_ABORTIFHUNG | SMTO_NORMAL, 3000, Some(&mut r)).0 != 0;
        if ok {
            let bok = GetDlgItem(dlg, IDOK.0).unwrap_or_default();
            let _ = PostMessageW(dlg, WM_COMMAND, WPARAM(IDOK.0 as usize), LPARAM(bok.0 as isize));
        } else {
            log!("executar: a Executar do Windows não respondeu ao texto");
        }
    });
    log!("executar: mandado para a Executar do Windows");
}
fn roda_como_admin(texto: &str) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
    }
    let (prog, args) = separar_comando(texto, |c| std::path::Path::new(&expandir(c)).exists());
    let (f, a) = (wz(&expandir(&prog)), wz(&expandir(&args)));
    let mut sei = SHELLEXECUTEINFOW { cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32, fMask: SEE_MASK_NOASYNC, lpVerb: w!("runas"), lpFile: pc(&f), lpParameters: if args.is_empty() { PCWSTR::null() } else { pc(&a) }, nShow: SW_SHOWNORMAL.0, ..Default::default() };
    unsafe {
        if ShellExecuteExW(&mut sei).is_err() {
            log!("executar: como administrador não abriu ({:?})", GetLastError());
        }
        CoUninitialize();
    }
}
/// Procurar…: o diálogo de abrir (o do Finder, com o DialogoMac ligado) numa thread, para o Shell não parar
fn procurar() {
    let st = g();
    if st.procurando {
        return;
    }
    st.procurando = true;
    let dono = st.wnd.0 as isize;
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let mut escolhido: Option<String> = None;
        if let Ok(d) = CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) {
            let (n1, f1, n2, f2) = (wz(&tr("Programas")), wz("*.exe;*.com;*.bat;*.cmd;*.ps1;*.msc;*.lnk"), wz(&tr("Todos os arquivos")), wz("*.*"));
            let tipos = [COMDLG_FILTERSPEC { pszName: pc(&n1), pszSpec: pc(&f1) }, COMDLG_FILTERSPEC { pszName: pc(&n2), pszSpec: pc(&f2) }];
            let _ = d.SetFileTypes(&tipos);
            let titulo = wz(&tr("Procurar"));
            let _ = d.SetTitle(pc(&titulo));
            if d.Show(HWND(dono as *mut _)).is_ok() {
                if let Ok(item) = d.GetResult() {
                    if let Ok(p) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                        escolhido = p.to_string().ok();
                        CoTaskMemFree(Some(p.0 as *const _));
                    }
                }
            }
        }
        CoUninitialize();
        let p = Box::into_raw(Box::new(escolhido.unwrap_or_default()));
        if PostMessageW(HWND(dono as *mut _), WM_EX_PROCURADO, WPARAM(0), LPARAM(p as isize)).is_err() {
            drop(Box::from_raw(p));
        }
    });
}
/// depois do OK: a original fechou (rodou) ou voltou a responder sozinha (o Windows mostrou um erro e ela continua
/// aberta): o painel volta com o texto
fn confere_espera() {
    let st = g();
    let t = st.target;
    unsafe {
        if t.0.is_null() || !IsWindow(t).as_bool() {
            let _ = KillTimer(st.wnd, T_ESPERA);
            st.esperando = false;
            st.target = HWND::default();
            return;
        }
        let passou = anim::now() - st.enviado_em;
        if passou > 120_000.0 {
            // dois minutos ocupada: devolve a janela do Windows e para de esperar
            let _ = KillTimer(st.wnd, T_ESPERA);
            st.esperando = false;
            devolve_original(t);
            st.target = HWND::default();
            log!("executar: a Executar do Windows ficou ocupada; voltou para a tela");
            return;
        }
        if passou < 900.0 || !IsWindowEnabled(t).as_bool() {
            return; // ainda rodando, ou com a caixa de erro do Windows aberta (o alerta do Mac cuida dela)
        }
        // responde? (numa thread: ocupada, ela não responde e o Shell não pode esperar)
        let h = t.0 as isize;
        let wnd = st.wnd.0 as isize;
        std::thread::spawn(move || {
            let mut r = 0usize;
            let viva = SendMessageTimeoutW(HWND(h as *mut _), WM_NULL, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 300, Some(&mut r)).0 != 0;
            if viva {
                let _ = PostMessageW(HWND(wnd as *mut _), WM_EX_VIVA, WPARAM(0), LPARAM(h));
            }
        });
    }
}

// ---------------------------------------------------------------- entrada

fn hit_botao(x: f32, y: f32) -> i32 {
    (0..3).find(|&i| in_rect(&g().btn[i], x, y)).map(|i| i as i32).unwrap_or(-1)
}
fn hit_linha(x: f32, y: f32) -> i32 {
    (0..g().sugs.len()).find(|&i| in_rect(&linha_rect(i), x, y)).map(|i| i as i32).unwrap_or(-1)
}
fn mudou_texto() {
    let st = g();
    st.sel = -1;
    st.caret_on = true;
    unsafe {
        SetTimer(st.wnd, T_CARET, 530, None);
        // pequena espera: digitando rápido, uma busca só
        SetTimer(st.wnd, T_SUGS, 60, None);
    }
    paint();
}
/// Tab: completa com a sugestão escolhida (ou a primeira); numa pasta, já com a barra para continuar
fn completar() {
    let st = g();
    if st.sugs.is_empty() {
        return;
    }
    let i = if st.sel >= 0 { st.sel as usize } else { 0 };
    let s_ = &st.sugs[i];
    let t = if s_.tipo == Tipo::Pasta { format!("{}\\", s_.texto) } else { s_.texto.clone() };
    st.campo.set_text(&t, false);
    let n = t.encode_utf16().count() as i32;
    st.campo.select(n, n);
    mudou_texto();
}
unsafe fn tecla(vk: VIRTUAL_KEY) {
    let st = g();
    let (shift, ctrl) = (GetKeyState(VK_SHIFT.0 as i32) < 0, GetKeyState(VK_CONTROL.0 as i32) < 0);
    match vk {
        VK_ESCAPE => cancelar(),
        VK_RETURN => aceitar(ctrl && shift),
        VK_DOWN => {
            if !st.sugs.is_empty() {
                st.sel = (st.sel + 1).min(st.sugs.len() as i32 - 1);
                paint();
            }
        }
        VK_UP => {
            st.sel = (st.sel - 1).max(-1);
            paint();
        }
        VK_TAB => completar(),
        _ if ctrl && vk.0 == 0x4F => procurar(), // Ctrl+O: Procurar…
        _ => {
            if st.campo.on_key(vk.0, shift, ctrl) {
                if [VK_LEFT, VK_RIGHT, VK_HOME, VK_END].contains(&vk) || (ctrl && (vk.0 == 0x41 || vk.0 == 0x43)) {
                    st.caret_on = true;
                    paint();
                } else {
                    mudou_texto();
                }
            }
        }
    }
}
/// a Executar do Windows sai da tela na hora, dentro do evento (só chamadas locais: classe, ids, posição assíncrona).
/// Esperar a mensagem posta deixava a janela do Windows piscar no canto antes do painel (o dialogs.rs a revela no SHOW)
fn esconde_ja(dlg: HWND) {
    unsafe {
        if !GetPropW(dlg, w!("ShellExecutarFora")).is_invalid() {
            return;
        }
        let mut wr = RECT::default();
        let _ = GetWindowRect(dlg, &mut wr);
        if wr.left > -30000 {
            guarda_lugar(dlg, &wr);
        }
        if SetWindowPos(dlg, None, -32000, -32000, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS).is_ok() {
            let _ = SetPropW(dlg, w!("ShellExecutarFora"), HANDLE(1 as *mut _));
        }
    }
}
unsafe extern "system" fn on_show(_: HWINEVENTHOOK, ev: u32, h: HWND, obj: i32, _: i32, _: u32, _: u32) {
    if (ev != EVENT_OBJECT_CREATE && ev != EVENT_OBJECT_SHOW) || obj != OBJID_WINDOW.0 || h.0.is_null() || GetAncestor(h, GA_ROOT) != h {
        return;
    }
    if classe(h) != "#32770" {
        return;
    }
    // no CREATE os controles quase sempre já existem (o evento chega depois, fora do processo); senão, no SHOW
    if ligado() && e_executar(h) {
        esconde_ja(h);
    }
    if ev == EVENT_OBJECT_SHOW && (ligado() || crate::desligar::ligado() || crate::propriedades::ligado() || crate::paineis::algum_ligado()) {
        let _ = PostMessageW(g().wnd, WM_EX_CHECK, WPARAM(0), LPARAM(h.0 as isize));
    }
}
unsafe extern "system" fn proc_(h: HWND, m: u32, w_: WPARAM, l: LPARAM) -> LRESULT {
    let st = g();
    match m {
        WM_EX_CHECK => {
            let t = HWND(l.0 as *mut _);
            if IsWindow(t).as_bool() && IsWindowVisible(t).as_bool() {
                if crate::desligar::e_desligar(t) {
                    crate::desligar::take(t); // Alt+F4 na área de trabalho (desligar.rs)
                } else if e_executar(t) {
                    take(t);
                } else if crate::paineis::take(t) {
                    // Cor ou Fonte do Windows (paineis.rs)
                } else {
                    crate::propriedades::olhar(t); // talvez a folha Propriedades (propriedades.rs, numa thread)
                }
            }
            LRESULT(0)
        }
        WM_EX_SUGS => {
            recebe(w_.0 as u64);
            LRESULT(0)
        }
        WM_EX_VIVA => {
            // a original respondeu e continua aberta depois do OK: o Windows não achou o que foi digitado
            if st.esperando && st.target.0 as isize == l.0 && IsWindow(st.target).as_bool() && IsWindowEnabled(st.target).as_bool() {
                let _ = KillTimer(h, T_ESPERA);
                st.esperando = false;
                let n = st.campo.text.len() as i32;
                st.campo.select(0, n);
                show();
                log!("executar: o Windows não abriu; o painel voltou");
            }
            LRESULT(0)
        }
        WM_EX_PROCURADO => {
            let p = Box::from_raw(l.0 as *mut String);
            st.procurando = false;
            if st.visivel {
                if !p.is_empty() {
                    let t = if p.contains(' ') { format!("\"{p}\"") } else { (*p).clone() };
                    st.campo.set_text(&t, false);
                    let n = t.encode_utf16().count() as i32;
                    st.campo.select(n, n);
                    mudou_texto();
                }
                frente();
            }
            LRESULT(0)
        }
        WM_EX_FRAME if st.fechando_em > 0.0 && !st.visivel => {
            ui::frame_ack(h, WM_EX_FRAME);
            let mo = anim::panel_out(anim::now() - st.fechando_em);
            let k = sc();
            let (wpx, hpx) = (W * k, painel_h() * k);
            ui::gpu_motion(&st.s, mo.scale, wpx / 2.0, hpx / 2.0, mo.fade);
            if st.glass {
                backdrop::fade(st.back, mo.fade, mo.scale, wpx / 2.0, hpx / 2.0);
            }
            if mo.done {
                some_ja();
            }
            LRESULT(0)
        }
        WM_EX_FRAME => {
            ui::frame_ack(h, WM_EX_FRAME);
            if st.visivel {
                paint();
            }
            if !st.visivel || anim::panel_in(anim::now() - st.open_at).done {
                ui::frame_clock(h, WM_EX_FRAME, false);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            match w_.0 {
                T_CARET => {
                    st.caret_on = !st.caret_on;
                    if st.visivel {
                        paint();
                    }
                }
                T_ESPERA => confere_espera(),
                T_SUGS => {
                    let _ = KillTimer(h, T_SUGS);
                    pedir(st.campo.string());
                }
                T_FORA => {
                    let _ = KillTimer(h, T_FORA);
                    let fg = GetForegroundWindow();
                    if !st.visivel || st.procurando || fg == h {
                        return LRESULT(0);
                    }
                    if fg == st.target {
                        frente(); // Win+R de novo: o Windows ativou a original (fora da tela); o painel volta para a frente
                    } else if !shell::nossa(fg) {
                        cancelar(); // clicou em outro lugar: fecha como o Spotlight (o texto volta no próximo Win+R)
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if loword(w_.0) == WA_INACTIVE && st.visivel {
                SetTimer(h, T_FORA, 150, None);
            }
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            tecla(VIRTUAL_KEY(w_.0 as u16));
            LRESULT(0)
        }
        WM_CHAR => {
            let c = w_.0 as u16;
            if c >= 32 && c != 127 {
                st.campo.on_char(c);
                mudou_texto();
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let k = sc();
            let (x, y) = (get_x_lparam(l) as f32 / k, get_y_lparam(l) as f32 / k);
            if st.arrastando {
                let mut c = POINT::default();
                let _ = GetCursorPos(&mut c);
                let _ = c;
                return LRESULT(0);
            }
            let (hb, hl) = (hit_botao(x, y), hit_linha(x, y));
            if st.press == -2 && GetKeyState(VK_LBUTTON.0 as i32) < 0 {
                // arrastando no campo: seleciona
                let tfc = fmt(13.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING);
                st.campo.click(ui::dw(), &tfc, pt(x, y), true);
                paint();
            } else if hb != st.hover || hl != st.hover_linha {
                st.hover = hb;
                st.hover_linha = hl;
                paint();
            }
            let mut te = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
            let _ = TrackMouseEvent(&mut te);
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if st.hover != -1 || st.hover_linha != -1 {
                st.hover = -1;
                st.hover_linha = -1;
                paint();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let k = sc();
            let (x, y) = (get_x_lparam(l) as f32 / k, get_y_lparam(l) as f32 / k);
            let b = hit_botao(x, y);
            if b >= 0 {
                st.press = b;
                st.hover = b;
                SetCapture(h);
                paint();
                return LRESULT(0);
            }
            let li = hit_linha(x, y);
            if li >= 0 {
                st.sel = li;
                if m == WM_LBUTTONDBLCLK {
                    aceitar(false);
                } else {
                    paint();
                }
                return LRESULT(0);
            }
            if in_rect(&inflate(campo_rect(), 3.0), x, y) {
                let tfc = fmt(13.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING);
                if m == WM_LBUTTONDBLCLK {
                    let n = st.campo.text.len() as i32;
                    st.campo.select(0, n);
                } else {
                    st.campo.click(ui::dw(), &tfc, pt(x, y), GetKeyState(VK_SHIFT.0 as i32) < 0);
                    st.press = -2;
                    SetCapture(h);
                }
                st.caret_on = true;
                paint();
                return LRESULT(0);
            }
            // o resto do painel arrasta (como a barra de uma janela do Mac)
            let _ = ReleaseCapture();
            let _ = SendMessageW(h, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), l);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let k = sc();
            let (x, y) = (get_x_lparam(l) as f32 / k, get_y_lparam(l) as f32 / k);
            let p = st.press;
            st.press = -1;
            let _ = ReleaseCapture();
            if p >= 0 && hit_botao(x, y) == p {
                match p {
                    0 => procurar(),
                    // o ×: com texto, limpa (como no Mac); vazio, fecha
                    _ if !st.campo.is_empty() => {
                        st.campo.set_text("", false);
                        mudou_texto();
                    }
                    _ => cancelar(),
                }
            }
            if st.visivel {
                paint();
            }
            LRESULT(0)
        }
        WM_MOVE => {
            if st.visivel {
                let mut r = RECT::default();
                let _ = GetWindowRect(h, &mut r);
                let _ = SetWindowPos(st.back, h, r.left, r.top, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
                if !st.shadow.0.is_null() {
                    let m_ = (70.0 * sc()) as i32;
                    let _ = SetWindowPos(st.shadow, st.back, r.left - m_, r.top - m_, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(h, &mut ps);
            let _ = EndPaint(h, &ps);
            LRESULT(0)
        }
        _ => DefWindowProcW(h, m, w_, l),
    }
}
unsafe extern "system" fn back_proc(h: HWND, m: u32, w_: WPARAM, l: LPARAM) -> LRESULT {
    if m == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    DefWindowProcW(h, m, w_, l)
}
pub fn create(hi: HINSTANCE) -> bool {
    let st = g();
    unsafe {
        RegisterClassW(&WNDCLASSW { style: CS_DBLCLKS, lpfnWndProc: Some(proc_), hInstance: hi, lpszClassName: w!("ShellExecutar"), hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), ..Default::default() });
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(back_proc), hInstance: hi, lpszClassName: w!("ShellExecutarFundo"), ..Default::default() });
        st.wnd = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP, w!("ShellExecutar"), w!("Executar"), WS_POPUP, 0, 0, 10, 10, None, None, hi, None).unwrap_or_default();
        st.back = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP, w!("ShellExecutarFundo"), w!(""), WS_POPUP, 0, 0, 10, 10, None, None, hi, None).unwrap_or_default();
        if st.wnd.0.is_null() || st.back.0.is_null() {
            return false;
        }
        st.glass = backdrop::attach(st.back);
        let corner: u32 = if st.glass { 1 } else { 2 };
        if !st.glass {
            let _ = DestroyWindow(st.back);
            st.back = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("ShellExecutarFundo"), w!(""), WS_POPUP, 0, 0, 10, 10, None, None, hi, None).unwrap_or_default();
            ui::acrylic(st.back, if ui::dark() { 0xE020_1E1E } else { 0xE0F6_F6F6 });
        }
        let _ = DwmSetWindowAttribute(st.back, DWMWINDOWATTRIBUTE(33), &corner as *const _ as *const _, 4);
        let none: u32 = 0xFFFF_FFFE;
        let _ = DwmSetWindowAttribute(st.back, DWMWINDOWATTRIBUTE(34), &none as *const _ as *const _, 4);
        apps::ours().push(st.wnd);
        apps::ours().push(st.back);
        st.s.hwnd = st.wnd;
        // sempre ouvindo (barato); o ajuste é lido a cada janela, então ligar e desligar não pede reiniciar o Shell
        st.hook = SetWinEventHook(EVENT_OBJECT_CREATE, EVENT_OBJECT_SHOW, None, Some(on_show), 0, 0, WINEVENT_OUTOFCONTEXT | shell::sem_proprio());
    }
    true
}
/// o Shell vai fechar: a Executar do Windows que estiver no painel volta para a tela
pub fn stop() {
    let st = g();
    unsafe {
        if !st.hook.is_invalid() {
            let _ = UnhookWinEvent(st.hook);
            st.hook = HWINEVENTHOOK::default();
        }
        if !st.target.0.is_null() && IsWindow(st.target).as_bool() {
            devolve_original(st.target);
        }
    }
}
/// modo foto: --painel=executar[:<texto digitado>]; sem texto, o histórico ("Recentes")
pub fn foto(tela_w: f32, tela_h: f32, texto: &str) {
    let st = g();
    st.foto = true;
    st.visivel = true;
    st.campo.set_text(texto, false);
    let n = st.campo.text.len() as i32;
    st.campo.select(n, n);
    st.sel = -1;
    let k = ui::foto_scale();
    st.s.foto_pos = ((tela_w - W) / 2.0 * k, tela_h * 0.22 * k);
    if !crate::foto::exemplo() {
        pedir(texto.to_string());
    } else {
        st.sugs.clear();
    }
    if st.sugs.is_empty() && texto.is_empty() {
        // sem histórico (outro usuário, ou o registro virtualizado do teste): um de exemplo
        st.sugs = ["cmd", "notepad", "regedit", "https://github.com/renzyxreal/WacOS"].iter().map(|t| Sug { texto: t.to_string(), tipo: if e_site(t) { Tipo::Site } else { Tipo::Historico }, img: None }).collect();
    }
    if !st.sugs.is_empty() {
        st.sel = 0;
    }
    paint();
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn mru_na_ordem_sem_repetir() {
        let vals = |c: char| match c {
            'a' => Some("notepad\\1".to_string()),
            'b' => Some("cmd\\1".to_string()),
            'c' => Some("CMD\\1".to_string()),
            'd' => Some("%LOCALAPPDATA%\\SpliceSettings\\license\\\\1".to_string()),
            _ => None,
        };
        assert_eq!(ordem_mru("dcbaz", vals), vec!["%LOCALAPPDATA%\\SpliceSettings\\license\\", "CMD", "notepad"]);
    }
    #[test]
    fn partes_da_linha() {
        assert_eq!(partes("%LOCALAPPDATA%\\Microsoft", "%LOCALAPPDATA%\\Mic"), (vec!["%LOCALAPPDATA%".to_string(), "Microsoft".to_string()], 3));
        assert_eq!(partes("C:\\Users\\x\\Docs\\Projetos", "C:\\Users\\x\\Docs\\P"), (vec!["x".to_string(), "Docs".to_string(), "Projetos".to_string()], 1));
        assert_eq!(partes("cmd -admin", "cm"), (vec!["cmd -admin".to_string()], 2));
    }
    #[test]
    fn dividir_caminhos() {
        assert_eq!(dividir("%LOCALAPPDATA%\\Spl"), Some(("%LOCALAPPDATA%\\".into(), "Spl".into())));
        assert_eq!(dividir("C:/Win"), Some(("C:/".into(), "Win".into())));
        assert_eq!(dividir("notepad"), None);
        assert_eq!(dividir("https://x.com/a"), None);
    }
    #[test]
    fn expande_variaveis_e_til() {
        std::env::set_var("WACOS_TESTE_EXEC", "C:\\Pasta Teste");
        assert_eq!(expandir("%WACOS_TESTE_EXEC%\\sub"), "C:\\Pasta Teste\\sub");
        let home = std::env::var("USERPROFILE").unwrap();
        assert_eq!(expandir("~/Documentos"), format!("{home}\\Documentos"));
        assert_eq!(expandir("~x"), "~x");
        assert_eq!(expandir("https://a.com/b"), "https://a.com/b");
    }
    #[test]
    fn separa_programa_e_argumentos() {
        let existe = |c: &str| c == "C:\\Program Files\\App\\app.exe";
        assert_eq!(separar_comando("\"C:\\a b\\x.exe\" -v", existe), ("C:\\a b\\x.exe".into(), "-v".into()));
        assert_eq!(separar_comando("C:\\Program Files\\App\\app.exe --modo 2", existe), ("C:\\Program Files\\App\\app.exe".into(), "--modo 2".into()));
        assert_eq!(separar_comando("notepad c:\\x.txt", existe), ("notepad".into(), "c:\\x.txt".into()));
        assert_eq!(separar_comando("regedit", existe), ("regedit".into(), String::new()));
    }
    #[test]
    fn sugestoes_do_historico_e_da_pasta() {
        let dir = std::env::temp_dir().join("wacos-teste-executar");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Alfa")).unwrap();
        std::fs::create_dir_all(dir.join("alvo")).unwrap();
        std::fs::write(dir.join("Altura.txt"), "x").unwrap();
        std::fs::write(dir.join("beta.txt"), "x").unwrap();
        std::env::set_var("WACOS_TESTE_EXEC_DIR", dir.to_string_lossy().to_string());
        let hist = vec!["cmd".to_string(), "calc".to_string(), "https://apple.com".to_string()];
        let s = sugestoes("c", &hist);
        assert_eq!(s, vec![("cmd".to_string(), Tipo::Historico), ("calc".to_string(), Tipo::Historico)]);
        assert_eq!(sugestoes("", &hist).len(), 3);
        assert_eq!(sugestoes("", &hist)[2].1, Tipo::Site);
        // o que já foi digitado inteiro não volta como sugestão
        assert!(sugestoes("cmd", &hist).is_empty());
        let s = sugestoes("%WACOS_TESTE_EXEC_DIR%\\al", &hist);
        let nomes: Vec<&str> = s.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(nomes, vec!["%WACOS_TESTE_EXEC_DIR%\\Alfa", "%WACOS_TESTE_EXEC_DIR%\\alvo", "%WACOS_TESTE_EXEC_DIR%\\Altura.txt"]);
        assert_eq!(s[0].1, Tipo::Pasta);
        assert_eq!(s[2].1, Tipo::Arquivo);
        // pasta que não existe: nada (sem travar)
        assert!(sugestoes("Z:\\nao\\existe\\x", &[]).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
