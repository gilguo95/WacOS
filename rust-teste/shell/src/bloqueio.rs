//! bloqueio.cpp: a tela de bloqueio do macOS (Win+L, menu da Apple → Bloquear Tela, tela apagada) e o bloqueio do Windows.
//! Desde 21/11/2026 (a pedido do usuário) o Shell não cria mais a tela: bloquear usa o do Windows (LockWorkStation).
//! O que segue ativo: a política DisableLockWorkstation (o Win+L chega ao Shell) só enquanto ele roda, o vigia em outro
//! processo (--vigia: o Shell sumiu sem avisar → apaga a política e, com a tela travada, bloqueia o Windows) e o
//! bloqueio na saída/queda. A tela do Mac continua aqui (desenho, senha conferida com LogonUserW ou a senha própria em
//! PBKDF2, Windows Hello), como no C++, e sai na foto (--painel=bloqueio[:senha|erro]).
#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use comum::windows::core::*;
use comum::windows::Foundation::IAsyncOperation;
use comum::windows::Security::Credentials::UI::*;
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::Graphics::Direct2D::Common::*;
use comum::windows::Win32::Graphics::Direct2D::*;
use comum::windows::Win32::Graphics::DirectWrite::*;
use comum::windows::Win32::Graphics::Dxgi::Common::*;
use comum::windows::Win32::Graphics::Gdi::*;
use comum::windows::Win32::NetworkManagement::NetManagement::*;
use comum::windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use comum::windows::Win32::Security::Cryptography::*;
use comum::windows::Win32::Security::*;
use comum::windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use comum::windows::Win32::System::Power::*;
use comum::windows::Win32::System::Registry::*;
use comum::windows::Win32::System::RemoteDesktop::*;
use comum::windows::Win32::System::Shutdown::*;
use comum::windows::Win32::System::SystemInformation::{GetLocalTime, GetTickCount64};
use comum::windows::Win32::System::Threading::*;
use comum::windows::Win32::System::WindowsProgramming::GetUserNameW;
use comum::windows::Win32::System::WinRT::IUserConsentVerifierInterop;
use comum::windows::Win32::UI::Input::KeyboardAndMouse::*;
use comum::windows::Win32::UI::WindowsAndMessaging::*;
use comum::*;

use crate::{anim, apps, dock, liquid, log, menubar, shell, ui};

const WM_BQ_FRAME: u32 = WM_APP + 50;
const WM_BQ_RESULT: u32 = WM_APP + 51;
const WM_BQ_HELLO: u32 = WM_APP + 52;
const IN_MS: f64 = 520.0;
const OUT_MS: f64 = 480.0;
const SHAKE_MS: f64 = 520.0;
const HIDDEN: i32 = 0;
const LOCKING: i32 = 1;
const LOCKED: i32 = 2;
const UNLOCKING: i32 = 3;
const FIELD_W: f32 = 120.0;
const FIELD_H: f32 = 20.5;
const AVATAR: f32 = 53.0;
const PBKDF2_ITER: u64 = 200_000;
/// GUID_CONSOLE_DISPLAY_STATE (a tela acendeu/apagou)
const GUID_CONSOLE_DISPLAY_STATE: GUID = GUID::from_u128(0x6fe69556_704a_47a0_8f24_c28d936fda47);
const POL_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Policies\\System");

static PHASE: AtomicI32 = AtomicI32::new(HIDDEN);
static HELLO_OK: AtomicBool = AtomicBool::new(false);
static HELLO_BUSY: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
struct Mon {
    h: HWND,
    s: ui::GpuSurface,
    r: RECT,
    primary: bool,
    /// papel de parede no tamanho do monitor (px)
    bg: Option<ID2D1Bitmap1>,
    /// desfocado e clareado: tinta do relógio (só o principal)
    vib: Option<ID2D1Bitmap1>,
}
#[derive(Default)]
struct S {
    hi: HINSTANCE,
    ctl: HWND,
    mons: Vec<Mon>,
    phase_at: f64,
    user: String,
    display: String,
    avatar_path: String,
    /// e-mail da conta Microsoft ligada à conta do Windows (vazio = conta local)
    msa: String,
    avatar_img: Option<ui::Img>,
    avatar: Option<ID2D1Bitmap>,
    /// só enquanto digita; zerado ao conferir/sair
    pw: Vec<u16>,
    checking: bool,
    menu_open: bool,
    preview: bool,
    fails: i32,
    menu_hover: i32,
    shake_at: f64,
    caret_at: f64,
    wait_until: u64,
    msg: String,
    end_event: HANDLE,
    locked_event: HANDLE,
    /// fomos nós que ligamos o DisableLockWorkstation (desligar ao sair)
    policy_set: bool,
    power_rc: RectF,
    menu_rc: RectF,
}
static SS: Global<Option<S>> = Global::new(None);
fn s() -> &'static mut S {
    SS.get().get_or_insert_with(|| S { menu_hover: -1, shake_at: -1e9, power_rc: rf(0.0, 0.0, 0.0, 0.0), menu_rc: rf(0.0, 0.0, 0.0, 0.0), ..Default::default() })
}
fn phase() -> i32 {
    PHASE.load(Ordering::SeqCst)
}
/// o Windows trata o Win+L antes de qualquer gancho: a política do usuário DisableLockWorkstation fica ligada SÓ enquanto
/// o Shell roda; ao sair, cair ou ser encerrado (vigia), ela é apagada antes de bloquear o Windows de verdade
fn policy_off() {
    unsafe {
        let mut k = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, POL_KEY, 0, KEY_SET_VALUE | KEY_QUERY_VALUE, &mut k).is_err() {
            return;
        }
        let _ = RegDeleteValueW(k, w!("DisableLockWorkstation"));
        let (mut vals, mut subs) = (1u32, 1u32);
        let _ = RegQueryInfoKeyW(k, PWSTR::null(), None, None, Some(&mut subs), None, None, Some(&mut vals), None, None, None, None);
        let _ = RegCloseKey(k);
        if vals == 0 && subs == 0 {
            let _ = RegDeleteKeyW(HKEY_CURRENT_USER, POL_KEY); // a chave não existia antes: não deixa rastro
        }
    }
}
/// bloqueio de verdade: a política precisa estar desligada, senão o LockWorkStation falha; com a política ligada pelo
/// administrador, desconectar a sessão leva à tela de login do Windows do mesmo jeito
fn lock_windows() {
    policy_off();
    s().policy_set = false;
    unsafe {
        if LockWorkStation().is_err() {
            let _ = WTSDisconnectSession(WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, false);
        }
    }
}
fn enabled() -> bool {
    shell::setting("bloqueio", "1") != "0"
}
fn wipe(v: &mut Vec<u16>) {
    for c in v.iter_mut() {
        unsafe { std::ptr::write_volatile(c, 0) };
    }
    v.clear();
}
// ---- senha própria da tela (opcional): só o resumo PBKDF2-SHA256 com sal, em %APPDATA%\Shell\bloqueio-senha.txt
fn pass_file() -> String {
    format!("{}\\Shell\\bloqueio-senha.txt", std::env::var("APPDATA").unwrap_or_default())
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
fn derive(pw: &[u16], salt: &[u8], iter: u64) -> Option<[u8; 32]> {
    unsafe {
        let mut alg = BCRYPT_ALG_HANDLE::default();
        if BCryptOpenAlgorithmProvider(&mut alg, BCRYPT_SHA256_ALGORITHM, None, BCRYPT_ALG_HANDLE_HMAC_FLAG).is_err() {
            return None;
        }
        let mut u = String::from_utf16_lossy(pw).into_bytes();
        let mut out = [0u8; 32];
        let ok = BCryptDeriveKeyPBKDF2(alg, Some(&u), Some(salt), iter, &mut out, 0).is_ok();
        for b in u.iter_mut() {
            std::ptr::write_volatile(b, 0);
        }
        let _ = BCryptCloseAlgorithmProvider(alg, 0);
        ok.then_some(out)
    }
}
fn has_own_password() -> bool {
    std::path::Path::new(&pass_file()).exists()
}
fn save_own_password(pw: &[u16]) -> bool {
    let mut salt = [0u8; 16];
    if unsafe { BCryptGenRandom(None, &mut salt, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.is_err() {
        return false;
    }
    let Some(h) = derive(pw, &salt, PBKDF2_ITER) else { return false };
    std::fs::write(pass_file(), format!("pbkdf2-sha256${PBKDF2_ITER}${}${}\n", hex(&salt), hex(&h))).is_ok()
}
/// 1 = certa, 0 = errada, -1 = arquivo ilegível (cai na senha do Windows)
fn check_own_password(pw: &[u16]) -> i32 {
    let Ok(t) = std::fs::read_to_string(pass_file()) else { return -1 };
    let p: Vec<&str> = t.trim().split('$').collect();
    if p.len() != 4 || p[0] != "pbkdf2-sha256" || p[2].len() != 32 || p[3].len() != 64 {
        return -1;
    }
    let Ok(iter) = p[1].parse::<u64>() else { return -1 };
    if iter < 1000 {
        return -1;
    }
    let salt: Vec<u8> = (0..16).filter_map(|i| u8::from_str_radix(&p[2][2 * i..2 * i + 2], 16).ok()).collect();
    if salt.len() != 16 {
        return -1;
    }
    let Some(h) = derive(pw, &salt, iter) else { return -1 };
    let got = hex(&h);
    let diff = got.bytes().zip(p[3].bytes()).fold(0u8, |a, (x, y)| a | (x ^ y)); // sem sair cedo
    if diff == 0 {
        1
    } else {
        0
    }
}
/// quem é o usuário: nome de exibição, foto da conta e se é conta Microsoft (a senha de verdade é a da conta Microsoft,
/// que o LogonUserW só confere com "MicrosoftAccount\<e-mail>": issue #8)
fn load_user() {
    let st = s();
    unsafe {
        let mut u = [0u16; 256];
        let mut n = u.len() as u32;
        let _ = GetUserNameW(PWSTR(u.as_mut_ptr()), &mut n);
        st.user = from_w(&u);
        st.display = st.user.clone();
        st.msa.clear();
        let mut p24: *mut u8 = std::ptr::null_mut();
        if NetUserGetInfo(None, PCWSTR(u.as_ptr()), 24, &mut p24) == NERR_Success && !p24.is_null() {
            let ui24 = &*(p24 as *const USER_INFO_24);
            if ui24.usri24_internet_identity.as_bool() && !ui24.usri24_internet_principal_name.is_null() {
                st.msa = ui24.usri24_internet_principal_name.to_string().unwrap_or_default();
            }
            NetApiBufferFree(Some(p24 as *const _));
        }
        log!("bloqueio: conta {}", if st.msa.is_empty() { "local" } else { "Microsoft" });
        let mut p2: *mut u8 = std::ptr::null_mut();
        if NetUserGetInfo(None, PCWSTR(u.as_ptr()), 2, &mut p2) == NERR_Success && !p2.is_null() {
            let ui2 = &*(p2 as *const USER_INFO_2);
            if !ui2.usri2_full_name.is_null() {
                let f = ui2.usri2_full_name.to_string().unwrap_or_default();
                if !f.is_empty() {
                    st.display = f;
                }
            }
            NetApiBufferFree(Some(p2 as *const _));
        }
        // a foto da conta (AccountPicture, pelo SID)
        let mut tok = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok).is_ok() {
            let mut buf = [0u8; 256];
            let mut got = 0u32;
            if GetTokenInformation(tok, TokenUser, Some(buf.as_mut_ptr() as *mut _), buf.len() as u32, &mut got).is_ok() {
                let mut sid = PWSTR::null();
                if ConvertSidToStringSidW((*(buf.as_ptr() as *const TOKEN_USER)).User.Sid, &mut sid).is_ok() {
                    let key = format!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\AccountPicture\\Users\\{}", sid.to_string().unwrap_or_default());
                    let _ = LocalFree(HLOCAL(sid.0 as *mut _));
                    for v in ["Image448", "Image424", "Image240", "Image192"] {
                        let mut p = [0u16; 260];
                        let mut cb = (p.len() * 2) as u32;
                        if RegGetValueW(HKEY_LOCAL_MACHINE, pc(&wz(&key)), pc(&wz(v)), RRF_RT_REG_SZ, None, Some(p.as_mut_ptr() as *mut _), Some(&mut cb)).is_ok() {
                            let path = from_w(&p);
                            if std::path::Path::new(&path).exists() {
                                st.avatar_path = path;
                                break;
                            }
                        }
                    }
                }
            }
            let _ = CloseHandle(tok);
        }
    }
    st.avatar_img = if st.avatar_path.is_empty() { None } else { ui::load_png(&st.avatar_path) };
    st.avatar = None;
}
// ---- texto
fn lay(t: &str, fam: &str, size: f32, wt: DWRITE_FONT_WEIGHT, box_w: f32, wrap: bool) -> Option<IDWriteTextLayout> {
    let tf = cjk::format(ui::dw(), fam, wt, DWRITE_FONT_STYLE_NORMAL, size, "pt-br").or_else(|| cjk::format(ui::dw(), &ui::family(), wt, DWRITE_FONT_STYLE_NORMAL, size, "pt-br"))?;
    unsafe {
        let _ = comum::cjk::alinhar(&tf, DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = comum::cjk::quebrar(&tf, if wrap { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP });
        ui::dw().CreateTextLayout(&w(t), &tf, box_w, 2000.0).ok()
    }
}
fn width_of(l: &IDWriteTextLayout) -> f32 {
    let mut m = DWRITE_TEXT_METRICS::default();
    unsafe {
        let _ = l.GetMetrics(&mut m);
    }
    m.width
}
/// desenha centrado em cx com a primeira linha de base em `base`
unsafe fn draw_at(dc: &ID2D1DeviceContext, l: &IDWriteTextLayout, cx: f32, base: f32, br: &ID2D1Brush) {
    let mut lm = [DWRITE_LINE_METRICS::default(); 4];
    let mut n = 0u32;
    let _ = l.GetLineMetrics(Some(&mut lm), &mut n);
    let b = if n > 0 { lm[0].baseline } else { 0.0 };
    dc.DrawTextLayout(pt(cx - l.GetMaxWidth() / 2.0, base - b), l, br, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
}
fn tahoe_lock() -> bool {
    liquid::on() || shell::setting("liquid_glass", "0") == "1"
}
fn date_text() -> String {
    let st = unsafe { GetLocalTime() };
    if tahoe_lock() {
        // macOS 26: data abreviada ("Thu Jun 19" / "qua. 11 de nov.")
        return comum::idioma::cap(&comum::idioma::date(&st, comum::idioma::D_WEEKDAY_SHORT));
    }
    comum::idioma::date(&st, comum::idioma::D_WEEKDAY_LONG) // "sexta-feira, 20 de novembro"
}
fn time_text() -> String {
    shell::hora(unsafe { &GetLocalTime() }, false, false) // 12 ou 24 horas (issue #43); sem AM/PM, como no Mac
}
/// fonte de entrada, como o Mac mostra no canto
fn input_name() -> String {
    unsafe {
        let k = GetKeyboardLayout(GetWindowThreadProcessId(GetForegroundWindow(), None));
        match (k.0 as usize & 0xFFFF) as u16 & 0x3FF {
            0x16 => return tr("Brasileiro"),
            0x09 => return tr("EUA"),
            0x0A => return tr("Espanhol"),
            _ => {}
        }
        let mut n = [0u16; 16];
        let _ = comum::windows::Win32::Globalization::GetLocaleInfoW((k.0 as u32) & 0xFFFF, comum::windows::Win32::Globalization::LOCALE_SABBREVLANGNAME, Some(&mut n));
        from_w(&n)
    }
}
// ---- papel de parede nítido (ou desfocado) cobrindo o monitor; e a tinta da vibração
fn make_target(dc: &ID2D1DeviceContext, w_: i32, h: i32, k: f32) -> Option<ID2D1Bitmap1> {
    unsafe {
        let props = D2D1_BITMAP_PROPERTIES1 { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0 * k, dpiY: 96.0 * k, bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET, colorContext: std::mem::ManuallyDrop::new(None) };
        dc.CreateBitmap(D2D_SIZE_U { width: w_ as u32, height: h as u32 }, None, 0, &props).ok()
    }
}
fn set_f32(e: &ID2D1Effect, i: u32, v: f32) {
    unsafe {
        let _ = e.SetValue(i, D2D1_PROPERTY_TYPE_FLOAT, &v.to_le_bytes());
    }
}
fn set_u32(e: &ID2D1Effect, i: u32, t: D2D1_PROPERTY_TYPE, v: u32) {
    unsafe {
        let _ = e.SetValue(i, t, &v.to_le_bytes());
    }
}
unsafe fn paint_bg(dc: &ID2D1DeviceContext, target: &ID2D1Bitmap1, src: Option<&ID2D1Bitmap>, sw: u32, sh: u32, wpx: i32, hpx: i32, blur_px: f32, over: Cor) {
    let old = dc.GetTarget().ok();
    let (mut dx, mut dy) = (96.0f32, 96.0f32);
    dc.GetDpi(&mut dx, &mut dy);
    let mut otr = mat::ident();
    dc.GetTransform(&mut otr);
    let foto = ui::em_foto(); // na foto o contexto já está desenhando (um BeginDraw só)
    dc.SetTarget(target);
    dc.SetDpi(96.0, 96.0);
    dc.SetTransform(&mat::ident());
    if !foto {
        dc.BeginDraw();
    }
    dc.Clear(Some(&col(0.10, 0.12, 0.45, 1.0))); // sem papel de parede: o azul do Sequoia
    if let Some(src) = src {
        let sc_ = (wpx as f32 / sw as f32).max(hpx as f32 / sh as f32);
        dc.SetTransform(&mat::mul(&mat::scale(sc_, sc_, 0.0, 0.0), &mat::trans((wpx as f32 - sw as f32 * sc_) / 2.0, (hpx as f32 - sh as f32 * sc_) / 2.0)));
        if blur_px > 0.0 {
            if let Ok(blur) = dc.CreateEffect(&CLSID_D2D1GaussianBlur) {
                blur.SetInput(0, src, true);
                set_f32(&blur, 0, blur_px / sc_); // STANDARD_DEVIATION
                set_u32(&blur, 2, D2D1_PROPERTY_TYPE_ENUM, 1); // BORDER_MODE: HARD
                if let Ok(img) = blur.GetOutput() {
                    dc.DrawImage(&img, None, None, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, D2D1_COMPOSITE_MODE_SOURCE_OVER);
                }
            }
        } else {
            dc.DrawBitmap(src, Some(&rf(0.0, 0.0, sw as f32, sh as f32)), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
        }
        dc.SetTransform(&mat::ident());
    }
    if over.a > 0.0 {
        if let Ok(br) = dc.CreateSolidColorBrush(&over, None) {
            dc.FillRectangle(&rf(0.0, 0.0, wpx as f32, hpx as f32), &br);
        }
    }
    if !foto {
        let _ = dc.EndDraw(None, None);
    }
    dc.SetTarget(old.as_ref());
    dc.SetDpi(dx, dy);
    dc.SetTransform(&otr);
}
fn build_bitmaps(dc: &ID2D1DeviceContext, m: &mut Mon, k: f32) {
    let (w_, h) = (m.r.right - m.r.left, m.r.bottom - m.r.top);
    let mut path = [0u16; 260];
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETDESKWALLPAPER, path.len() as u32, Some(path.as_mut_ptr() as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    let mut path = from_w(&path);
    // fundo escolhido no Ajustes do Sistema > Tela Bloqueada
    let own = shell::setting("bloqueio_fundo", "");
    if !own.is_empty() && std::path::Path::new(&own).exists() {
        path = own;
    }
    let img = if path.is_empty() { None } else { ui::load_photo(&path, 4096) };
    let rt: ID2D1RenderTarget = dc.cast().unwrap();
    let src = img.as_ref().and_then(|i| ui::bitmap(&rt, i.w, i.h, &i.px));
    let (sw, sh) = img.as_ref().map(|i| (i.w, i.h)).unwrap_or((1, 1));
    let blur = shell::setting("bloqueio_desfoque", "0") == "1";
    unsafe {
        m.bg = make_target(dc, w_, h, k);
        if let Some(bg) = &m.bg {
            paint_bg(dc, bg, src.as_ref(), sw, sh, w_, h, if blur { 40.0 * k } else { 0.0 }, col(0.0, 0.0, 0.0, if blur { 0.18 } else { 0.04 }));
        }
        if m.primary {
            m.vib = make_target(dc, w_, h, k);
            if let Some(v) = &m.vib {
                paint_bg(dc, v, src.as_ref(), sw, sh, w_, h, 28.0 * k, col(1.0, 1.0, 1.0, 0.66));
            }
        }
    }
}
fn free_mon(m: &mut Mon) {
    ui::gpu_free(&mut m.s);
    if !m.h.0.is_null() {
        unsafe {
            let _ = DestroyWindow(m.h);
        }
    }
    *m = Mon::default();
}
fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}
unsafe fn glyph(dc: &ID2D1DeviceContext, br: &ID2D1SolidColorBrush, g: u16, size: f32, c: Ponto) {
    if let Some(l) = lay(&String::from_utf16_lossy(&[g]), &ui::icon_family(), size, DWRITE_FONT_WEIGHT_NORMAL, 60.0, false) {
        let mut tm = DWRITE_TEXT_METRICS::default();
        let _ = l.GetMetrics(&mut tm);
        dc.DrawTextLayout(pt(c.x - 30.0, c.y - tm.height / 2.0), &l, br, D2D1_DRAW_TEXT_OPTIONS_NONE);
    }
}
/// Tahoe: o relógio de vidro: algarismos finos, translúcidos (o papel de parede aparece através deles, clareado), com um
/// fio de luz na borda de cada algarismo e uma sombra suave embaixo
unsafe fn glass_text(dc: &ID2D1DeviceContext, l: &IDWriteTextLayout, cx: f32, base: f32, vib: Option<&ID2D1BitmapBrush1>, a: f32) {
    let Ok(white) = dc.CreateSolidColorBrush(&col(1.0, 1.0, 1.0, 1.0), None) else { return };
    let mut tr_ = mat::ident();
    dc.GetTransform(&mut tr_);
    // máscara: o texto em branco, nas coordenadas da tela (já com a transformação da animação)
    let mask = dc.CreateCommandList().ok();
    if let Some(mk) = &mask {
        let old = dc.GetTarget().ok();
        dc.SetTarget(mk);
        draw_at(dc, l, cx, base, &white.cast().unwrap());
        dc.SetTarget(old.as_ref());
        let _ = mk.Close();
    }
    dc.SetTransform(&mat::ident());
    if let Some(mk) = &mask {
        if let Ok(shadow) = dc.CreateEffect(&CLSID_D2D1Shadow) {
            // sombra suave embaixo (o vidro "flutua" sobre o papel de parede)
            shadow.SetInput(0, mk, true);
            set_f32(&shadow, 0, 7.0);
            let c4 = [0f32, 0.0, 0.0, 0.16 * a];
            let bytes: Vec<u8> = c4.iter().flat_map(|f| f.to_le_bytes()).collect();
            let _ = shadow.SetValue(1, D2D1_PROPERTY_TYPE_VECTOR4, &bytes);
            if let Ok(img) = shadow.GetOutput() {
                dc.DrawImage(&img, Some(&pt(0.0, 3.0)), None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
            }
        }
    }
    dc.SetTransform(&tr_);
    // corpo: o papel de parede (desfocado e clareado) através do algarismo, mais um véu branco leve
    if let Some(v) = vib {
        v.SetOpacity(0.55 * a);
        draw_at(dc, l, cx, base, &v.cast().unwrap());
    }
    white.SetOpacity(if vib.is_some() { 0.30 } else { 0.62 } * a);
    draw_at(dc, l, cx, base, &white.cast().unwrap());
    dc.SetTransform(&mat::ident());
    if let Some(mk) = &mask {
        // o fio de luz: a máscara menos ela mesma encolhida
        if let (Ok(erode), Ok(ring)) = (dc.CreateEffect(&CLSID_D2D1Morphology), dc.CreateEffect(&CLSID_D2D1Composite)) {
            erode.SetInput(0, mk, true);
            set_u32(&erode, 0, D2D1_PROPERTY_TYPE_ENUM, 0); // ERODE
            set_u32(&erode, 1, D2D1_PROPERTY_TYPE_UINT32, 3);
            set_u32(&erode, 2, D2D1_PROPERTY_TYPE_UINT32, 3);
            ring.SetInput(0, mk, true);
            if let Ok(eo) = erode.GetOutput() {
                ring.SetInput(1, &eo, true);
            }
            set_u32(&ring, 0, D2D1_PROPERTY_TYPE_ENUM, D2D1_COMPOSITE_MODE_DESTINATION_OUT.0 as u32);
            let lp = D2D1_LAYER_PARAMETERS1 { contentBounds: rf(-1e7, -1e7, 1e7, 1e7), geometricMask: std::mem::ManuallyDrop::new(None), maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, maskTransform: mat::ident(), opacity: 0.72 * a, opacityBrush: std::mem::ManuallyDrop::new(None), layerOptions: D2D1_LAYER_OPTIONS1_NONE };
            dc.PushLayer(&lp, None);
            if let Ok(img) = ring.GetOutput() {
                dc.DrawImage(&img, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
            }
            dc.PopLayer();
        }
    }
    dc.SetTransform(&tr_);
}
/// geometria do bloco de baixo (DIPs): (cx, centro da foto, linha de base do nome, topo do campo)
fn geo(w_: f32, h: f32) -> (f32, f32, f32, f32) {
    (w_ / 2.0, h - 164.0, h - 115.0, h - 100.5)
}
unsafe fn draw(dc: &ID2D1DeviceContext, m: &Mon, ww: f32, hh: f32, now: f64) {
    let st = s();
    let ph = phase();
    let t = (now - st.phase_at) as f32;
    // fundo: entra suave; sai suave revelando a mesa (o mesmo papel de parede)
    let (mut bg_a, mut top_a, mut top_dy, mut top_sc, mut bot_a, mut bot_dy) = (1.0f32, 1.0f32, 0.0f32, 1.0f32, 1.0f32, 0.0f32);
    if ph == LOCKING {
        bg_a = anim::ease(clamp01(t / 300.0));
        let k = anim::spring(t / 1000.0, 0.5, 0.92);
        top_a = anim::ease(clamp01((t - 60.0) / 380.0));
        top_sc = 1.06 - 0.06 * k;
        top_dy = -10.0 * (1.0 - k);
        bot_a = anim::ease(clamp01((t - 160.0) / 320.0));
        bot_dy = 14.0 * (1.0 - anim::ease(clamp01((t - 160.0) / 360.0)));
    } else if ph == UNLOCKING {
        bot_a = 1.0 - anim::ease(clamp01(t / 180.0));
        top_a = 1.0 - anim::ease_in_out(clamp01((t - 40.0) / 300.0));
        top_dy = -46.0 * anim::ease_in_out(clamp01(t / 380.0));
        bg_a = 1.0 - anim::ease_in_out(clamp01((t - 120.0) / (OUT_MS as f32 - 120.0)));
    }
    let mut base = mat::ident();
    dc.GetTransform(&mut base);
    if let Some(bg) = &m.bg {
        dc.DrawBitmap(bg, Some(&rf(0.0, 0.0, ww, hh)), bg_a, D2D1_INTERPOLATION_MODE_LINEAR, None, None);
    }
    if !m.primary {
        return;
    }
    let Ok(br) = dc.CreateSolidColorBrush(&col(1.0, 1.0, 1.0, 1.0), None) else { return };
    let vib: Option<ID2D1BitmapBrush1> = m.vib.as_ref().and_then(|v| dc.CreateBitmapBrush(v, None, None).ok());
    // data e relógio, com a tinta do papel de parede
    let mm = mat::mul(&mat::scale(top_sc, top_sc, ww / 2.0, 200.0), &mat::trans(0.0, top_dy));
    dc.SetTransform(&mat::mul(&mm, &base));
    let ink: ID2D1Brush = match &vib {
        Some(v) => {
            // a tinta acompanha a tela, não o texto: a transformação inversa
            let mut inv = mm;
            let det = inv.M11 * inv.M22 - inv.M12 * inv.M21;
            if det != 0.0 {
                let (a, b, c, d, e, f) = (mm.M11, mm.M12, mm.M21, mm.M22, mm.M31, mm.M32);
                inv.M11 = d / det;
                inv.M12 = -b / det;
                inv.M21 = -c / det;
                inv.M22 = a / det;
                inv.M31 = (c * f - d * e) / det;
                inv.M32 = (b * e - a * f) / det;
            }
            v.SetTransform(&inv);
            v.cast().unwrap()
        }
        None => br.cast().unwrap(),
    };
    if tahoe_lock() {
        // macOS 26: data menor e branca; relógio fino de vidro (medidas do vídeo, 1080p)
        br.SetColor(&col(1.0, 1.0, 1.0, 0.92 * top_a));
        if let Some(l) = lay(&date_text(), "SF Pro Display", 25.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, ww, false) {
            draw_at(dc, &l, ww / 2.0, 122.0, &br.cast().unwrap());
        }
        if let Some(l) = lay(&time_text(), "SF Pro Display", 124.0, DWRITE_FONT_WEIGHT_NORMAL, ww, false) {
            glass_text(dc, &l, ww / 2.0, 238.0, vib.as_ref(), top_a);
        }
    } else {
        if let Some(l) = lay(&date_text(), "SF Pro Display", 28.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, ww, false) {
            ink.SetOpacity(0.92 * top_a);
            if vib.is_none() {
                br.SetColor(&col(1.0, 1.0, 1.0, 0.75 * top_a));
            }
            draw_at(dc, &l, ww / 2.0, 125.0, &ink);
        }
        if let Some(l) = lay(&time_text(), "SF Pro Display", 133.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, ww, false) {
            ink.SetOpacity(0.97 * top_a);
            if vib.is_none() {
                br.SetColor(&col(1.0, 1.0, 1.0, 0.80 * top_a));
            }
            draw_at(dc, &l, ww / 2.0, 248.0, &ink);
        }
    }
    dc.SetTransform(&base);
    br.SetOpacity(1.0);
    // canto de cima: fonte de entrada, bateria (se houver), energia
    {
        let (y, mut x) = (10.0, ww - 25.0);
        br.SetColor(&col(1.0, 1.0, 1.0, if st.menu_open { 1.0 } else { 0.92 } * top_a));
        glyph(dc, &br, 0xE7E8, 13.0, pt(x, y + 1.0));
        st.power_rc = rf(x - 11.0, 0.0, x + 11.0, 22.0);
        x -= 28.0;
        let mut ps = SYSTEM_POWER_STATUS::default();
        if GetSystemPowerStatus(&mut ps).is_ok() && ps.BatteryFlag != 128 && ps.BatteryFlag != 255 && ps.BatteryLifePercent <= 100 {
            let b = rf(x - 11.0, y - 5.0, x + 9.0, y + 5.0);
            br.SetColor(&col(1.0, 1.0, 1.0, 0.55 * top_a));
            dc.DrawRoundedRectangle(&rr(b, 2.5, 2.5), &br, 1.0, None);
            dc.FillRectangle(&rf(b.right + 1.2, y - 1.8, b.right + 2.4, y + 1.8), &br);
            br.SetColor(&col(1.0, 1.0, 1.0, 0.95 * top_a));
            let f = ps.BatteryLifePercent as f32 / 100.0;
            dc.FillRoundedRectangle(&rr(rf(b.left + 1.5, b.top + 1.5, b.left + 1.5 + (b.right - b.left - 3.0) * f, b.bottom - 1.5), 1.2, 1.2), &br);
            x -= 32.0;
        }
        br.SetColor(&col(1.0, 1.0, 1.0, 0.92 * top_a));
        glyph(dc, &br, 0xE765, 14.0, pt(x, y + 1.0));
        if let Some(l) = lay(&input_name(), "SF Pro Text", 11.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, 200.0, false) {
            draw_at(dc, &l, x - 14.0 - width_of(&l) / 2.0, 14.0, &br.cast().unwrap());
        }
    }
    // bloco de baixo: foto, nome, campo, dica
    let (cx, avatar_cy, name_base, field_top) = geo(ww, hh);
    dc.SetTransform(&mat::mul(&mat::trans(0.0, bot_dy), &base));
    let av = ell(pt(cx, avatar_cy), AVATAR / 2.0, AVATAR / 2.0);
    if st.avatar.is_none() {
        if let Some(i) = &st.avatar_img {
            st.avatar = ui::bitmap(&dc.cast().unwrap(), i.w, i.h, &i.px);
        }
    }
    if let (Some(a), Some(i)) = (&st.avatar, &st.avatar_img) {
        let props = D2D1_BITMAP_BRUSH_PROPERTIES1 { extendModeX: D2D1_EXTEND_MODE_CLAMP, extendModeY: D2D1_EXTEND_MODE_CLAMP, interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR };
        if let Ok(ab) = dc.CreateBitmapBrush(a, Some(&props), None) {
            let sc_ = AVATAR / i.w.min(i.h) as f32;
            ab.SetTransform(&mat::mul(&mat::scale(sc_, sc_, 0.0, 0.0), &mat::trans(cx - i.w as f32 * sc_ / 2.0, avatar_cy - i.h as f32 * sc_ / 2.0)));
            ab.SetOpacity(bot_a);
            dc.FillEllipse(&av, &ab);
        }
    } else {
        // sem foto: monograma no cinza do Mac
        br.SetColor(&col(0.56, 0.56, 0.60, bot_a));
        dc.FillEllipse(&av, &br);
        br.SetColor(&col(1.0, 1.0, 1.0, bot_a));
        let mut ini: String = st.display.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into());
        if let Some(sp) = st.display.rfind(' ') {
            if let Some(c) = st.display[sp + 1..].chars().next() {
                ini.extend(c.to_uppercase());
            }
        }
        if let Some(l) = lay(&ini, "SF Pro Rounded", 22.0, DWRITE_FONT_WEIGHT_MEDIUM, 100.0, false) {
            draw_at(dc, &l, cx, avatar_cy + 8.0, &br.cast().unwrap());
        }
    }
    br.SetColor(&col(1.0, 1.0, 1.0, bot_a));
    if let Some(l) = lay(&st.display, "SF Pro Text", 13.0, DWRITE_FONT_WEIGHT_BOLD, 400.0, false) {
        draw_at(dc, &l, cx, name_base, &br.cast().unwrap());
    }
    // campo da senha (chacoalha quando erra)
    let stt = ((now - st.shake_at) / SHAKE_MS) as f32;
    let sx = if (0.0..1.0).contains(&stt) { 15.0 * (stt * 2.0 * std::f32::consts::PI * 3.5).sin() * (1.0 - stt).powf(1.6) } else { 0.0 };
    let f = rf(cx - FIELD_W / 2.0 + sx, field_top, cx + FIELD_W / 2.0 + sx, field_top + FIELD_H);
    let waiting = GetTickCount64() < st.wait_until;
    br.SetColor(&col(1.0, 1.0, 1.0, if waiting { 0.22 } else { 0.36 } * bot_a));
    dc.FillRoundedRectangle(&rr(f, FIELD_H / 2.0, FIELD_H / 2.0), &br);
    let cy = (f.top + f.bottom) / 2.0;
    let caret_on = ((now - st.caret_at) % 1060.0) < 530.0;
    if !st.pw.is_empty() {
        // bolinhas
        br.SetColor(&col(1.0, 1.0, 1.0, 0.95 * bot_a));
        let mut x = f.left + 11.0;
        for _ in 0..st.pw.len() {
            if x >= f.right - 26.0 {
                break;
            }
            dc.FillEllipse(&ell(pt(x, cy), 2.6, 2.6), &br);
            x += 7.2;
        }
        if !st.checking && caret_on {
            dc.FillRectangle(&rf(x - 1.5, cy - 6.0, x - 0.5, cy + 6.0), &br);
        }
    } else if let Some(l) = lay(&tr(if waiting { "Aguarde…" } else { "Digite a Senha" }), "SF Pro Text", 11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, 300.0, false) {
        br.SetColor(&col(1.0, 1.0, 1.0, 0.55 * bot_a));
        draw_at(dc, &l, f.left + 10.0 + width_of(&l) / 2.0, cy + 4.0, &br.cast().unwrap());
        if !st.checking && !waiting && caret_on {
            br.SetColor(&col(1.0, 1.0, 1.0, 0.9 * bot_a));
            dc.FillRectangle(&rf(f.left + 9.0, cy - 6.0, f.left + 10.0, cy + 6.0), &br);
        }
    }
    if GetKeyState(VK_CAPITAL.0 as i32) & 1 != 0 {
        // Caps Lock ligado, como no Mac
        br.SetColor(&col(1.0, 1.0, 1.0, 0.8 * bot_a));
        if let Some(l) = lay("⇪", "SF Pro Text", 11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, 30.0, false) {
            draw_at(dc, &l, f.right - if st.pw.is_empty() { 11.0 } else { 27.0 }, cy + 4.0, &br.cast().unwrap());
        }
    }
    let c = pt(f.right - 11.0, cy);
    if st.checking {
        // girando enquanto confere (uma volta por segundo)
        let a0 = ((now / 1000.0 * 6.283) % 6.283) as f32;
        for i in 0..8 {
            let a = a0 + i as f32 * 0.785;
            br.SetColor(&col(1.0, 1.0, 1.0, (0.2 + 0.8 * i as f32 / 7.0) * bot_a));
            dc.DrawLine(pt(c.x + 3.0 * a.cos(), c.y + 3.0 * a.sin()), pt(c.x + 6.0 * a.cos(), c.y + 6.0 * a.sin()), &br, 1.3, None);
        }
    } else if !st.pw.is_empty() {
        // botão de entrar (seta no círculo)
        br.SetColor(&col(1.0, 1.0, 1.0, 0.38 * bot_a));
        dc.FillEllipse(&ell(c, 7.5, 7.5), &br);
        br.SetColor(&col(1.0, 1.0, 1.0, 0.95 * bot_a));
        draw_strokes(dc, &br, &[(pt(c.x - 3.5, c.y), pt(c.x + 3.5, c.y)), (pt(c.x + 0.5, c.y - 3.0), pt(c.x + 3.6, c.y)), (pt(c.x + 0.5, c.y + 3.0), pt(c.x + 3.6, c.y))], 1.4, None);
    }
    let mut hint = st.msg.clone();
    if hint.is_empty() && HELLO_OK.load(Ordering::SeqCst) && st.pw.is_empty() {
        hint = tr("Pressione Enter para usar o Windows Hello");
    }
    if !hint.is_empty() {
        if let Some(l) = lay(&hint, "SF Pro Text", 10.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, 190.0, true) {
            br.SetColor(&col(1.0, 1.0, 1.0, 0.80 * bot_a));
            draw_at(dc, &l, cx, f.bottom + 15.0, &br.cast().unwrap());
        }
    }
    dc.SetTransform(&base);
    // menu de energia
    if st.menu_open && ph == LOCKED {
        let items = [tr("Suspender"), tr("Reiniciar…"), tr("Desligar…")];
        let (mw, ih) = (150.0, 22.0);
        let (mx, my) = ((ww - mw - 6.0).min(st.power_rc.left), 26.0);
        st.menu_rc = rf(mx, my, mx + mw, my + 10.0 + ih * 3.0);
        br.SetColor(&col(0.14, 0.14, 0.18, 0.82));
        dc.FillRoundedRectangle(&rr(st.menu_rc, 8.0, 8.0), &br);
        br.SetColor(&col(1.0, 1.0, 1.0, 0.16));
        dc.DrawRoundedRectangle(&rr(rf(mx + 0.5, my + 0.5, mx + mw - 0.5, st.menu_rc.bottom - 0.5), 7.5, 7.5), &br, 1.0, None);
        for (i, it) in items.iter().enumerate() {
            let r = rf(mx + 5.0, my + 5.0 + i as f32 * ih, mx + mw - 5.0, my + 5.0 + (i + 1) as f32 * ih);
            if i as i32 == st.menu_hover {
                br.SetColor(&col(0.04, 0.47, 1.0, 1.0));
                dc.FillRoundedRectangle(&rr(r, 4.0, 4.0), &br);
            }
            br.SetColor(&col(1.0, 1.0, 1.0, 0.95));
            if let Some(l) = lay(it, "SF Pro Text", 13.0, DWRITE_FONT_WEIGHT_NORMAL, 300.0, false) {
                draw_at(dc, &l, r.left + 9.0 + width_of(&l) / 2.0, (r.top + r.bottom) / 2.0 + 4.5, &br.cast().unwrap());
            }
        }
    }
}
fn paint_all() {
    let now = anim::now();
    let st = s();
    for i in 0..st.mons.len() {
        let m = &mut st.mons[i];
        if m.h.0.is_null() {
            continue;
        }
        let k = ui::scale(m.h);
        let (w_, h) = (m.r.right - m.r.left, m.r.bottom - m.r.top);
        let Some(dc) = ui::gpu_begin(&mut m.s, w_, h, k) else { continue };
        unsafe { draw(&dc, &st.mons[i], w_ as f32 / k, h as f32 / k, now) };
        ui::gpu_end(&mut st.mons[i].s);
    }
}
fn primary_idx() -> Option<usize> {
    let st = s();
    st.mons.iter().position(|m| m.primary).or(if st.mons.is_empty() { None } else { Some(0) })
}
fn primary_h() -> HWND {
    primary_idx().map(|i| s().mons[i].h).unwrap_or_default()
}
/// a tela de bloqueio fica por cima de tudo e com o teclado
fn assert_top(focus: bool) {
    if HELLO_BUSY.load(Ordering::SeqCst) {
        return; // a janela do Windows Hello precisa ficar na frente
    }
    unsafe {
        for m in &s().mons {
            if !m.h.0.is_null() {
                let _ = SetWindowPos(m.h, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
            }
        }
        let p = primary_h();
        if focus && !p.0.is_null() && GetForegroundWindow() != p {
            let _ = SetForegroundWindow(p);
            let _ = SetFocus(p);
        }
    }
}
/// fim da animação de desbloquear
fn finish() {
    let st = s();
    ui::frame_clock(primary_h(), WM_BQ_FRAME, false);
    for m in st.mons.iter_mut() {
        free_mon(m);
    }
    st.mons.clear();
    st.avatar = None;
    PHASE.store(HIDDEN, Ordering::SeqCst);
    unsafe {
        if !st.locked_event.is_invalid() {
            let _ = ResetEvent(st.locked_event);
        }
    }
    log!("bloqueio: tela liberada");
}
fn unlock(why: &str) {
    let st = s();
    if phase() != LOCKED && phase() != LOCKING {
        return;
    }
    log!("bloqueio: desbloqueado ({why})");
    wipe(&mut st.pw);
    st.menu_open = false;
    st.msg.clear();
    st.fails = 0;
    st.wait_until = 0;
    PHASE.store(UNLOCKING, Ordering::SeqCst);
    st.phase_at = anim::now();
    if !st.preview {
        dock::set_fullscreen(false);
        menubar::set_fullscreen(false, HMONITOR::default(), HWND::default());
    }
    ui::frame_clock(primary_h(), WM_BQ_FRAME, true);
}
const MSG_ESQUECEU: &str = "Senha incorreta. Esqueceu? Ctrl\u{2060}+\u{2060}Alt\u{2060}+\u{2060}Del → Bloquear usa o PIN do Windows.";
fn fail() {
    let st = s();
    st.fails += 1;
    st.shake_at = anim::now();
    unsafe {
        let _ = comum::windows::Win32::System::Diagnostics::Debug::MessageBeep(MESSAGEBOX_STYLE(0xFFFF_FFFF));
    }
    let wait = match st.fails {
        3 => 60_000,
        4 => 5 * 60_000,
        f if f >= 5 => 15 * 60_000,
        _ => 0,
    };
    if wait > 0 {
        st.wait_until = unsafe { GetTickCount64() } + wait;
        st.msg = tr(if wait == 60_000 { "Tente novamente em 1 minuto. Ou Ctrl\u{2060}+\u{2060}Alt\u{2060}+\u{2060}Del → Bloquear e use o Windows." } else { "Tente novamente mais tarde. Ou Ctrl\u{2060}+\u{2060}Alt\u{2060}+\u{2060}Del → Bloquear e use o PIN do Windows." });
    } else if st.fails >= 2 {
        st.msg = tr(MSG_ESQUECEU);
    }
}
/// Windows Hello (o "Touch ID" daqui): rosto, digital ou o PIN, na janela do próprio Windows
fn start_hello(h: HWND) {
    if !HELLO_OK.load(Ordering::SeqCst) || HELLO_BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    let hk = h.0 as isize;
    std::thread::spawn(move || {
        let ok = (|| -> Result<bool> {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let interop = factory::<UserConsentVerifier, IUserConsentVerifierInterop>()?;
                let op: IAsyncOperation<UserConsentVerificationResult> = interop.RequestVerificationForWindowAsync(HWND(hk as *mut _), &HSTRING::from(tr("Desbloquear a tela")))?;
                Ok(op.get()? == UserConsentVerificationResult::Verified)
            }
        })()
        .unwrap_or(false);
        unsafe {
            let _ = PostMessageW(HWND(hk as *mut _), WM_BQ_HELLO, WPARAM(ok as usize), LPARAM(0));
        }
    });
}
const ERROR_LOGON_FAILURE_: u32 = 1326;
const ERROR_ACCOUNT_RESTRICTION_: u32 = 1327;
const ERROR_ACCOUNT_LOCKED_OUT_: u32 = 1909;
fn logon(user: &str, dom: Option<&str>, pw: &[u16]) -> (bool, u32) {
    unsafe {
        let mut tok = HANDLE::default();
        let mut pwz = pw.to_vec();
        pwz.push(0);
        let dw = dom.map(wz);
        let r = LogonUserW(pc(&wz(user)), dw.as_ref().map(|d| pc(d)).unwrap_or(PCWSTR::null()), PCWSTR(pwz.as_ptr()), LOGON32_LOGON_INTERACTIVE, LOGON32_PROVIDER_DEFAULT, &mut tok);
        let e = if r.is_ok() { 0 } else { GetLastError().0 };
        for c in pwz.iter_mut() {
            std::ptr::write_volatile(c, 0);
        }
        if !tok.is_invalid() {
            let _ = CloseHandle(tok);
        }
        (r.is_ok(), e)
    }
}
fn submit(h: HWND) {
    let st = s();
    if st.checking || phase() != LOCKED || st.preview {
        return;
    }
    if unsafe { GetTickCount64() } < st.wait_until {
        st.shake_at = anim::now();
        return;
    }
    if st.pw.is_empty() {
        start_hello(h);
        return;
    }
    st.checking = true;
    let mut pw = st.pw.clone(); // cópia só para a thread, zerada logo depois
    wipe(&mut st.pw);
    let (user, msa) = (st.user.clone(), st.msa.clone());
    let hk = h.0 as isize;
    std::thread::spawn(move || {
        let own = if has_own_password() { check_own_password(&pw) } else { -1 }; // senha própria da tela, se definida
        let (mut ok, mut err);
        if own >= 0 {
            ok = own == 1;
            err = if ok { 0 } else { ERROR_LOGON_FAILURE_ };
        } else if !msa.is_empty() {
            // conta Microsoft: primeiro pelo e-mail; só se o Windows não souber responder por esse caminho (erro que não é
            // "senha errada"), pelo nome local. Uma tentativa por Enter: cada erro conta para o bloqueio de conta
            (ok, err) = logon(&format!("MicrosoftAccount\\{msa}"), None, &pw);
            if !ok && err != ERROR_LOGON_FAILURE_ && err != ERROR_ACCOUNT_LOCKED_OUT_ {
                log!("bloqueio: conta Microsoft pelo e-mail deu {err}; tentando pelo nome local");
                (ok, err) = logon(&user, Some("."), &pw);
            }
        } else {
            (ok, err) = logon(&user, Some("."), &pw);
        }
        let had_text = !pw.is_empty();
        // parece um PIN (só algarismos): o PIN do Windows Hello não passa pelo LogonUserW
        let pin_like = (4..=32).contains(&pw.len()) && pw.iter().all(|c| (b'0' as u16..=b'9' as u16).contains(c));
        wipe(&mut pw);
        let l = err as isize | if had_text { 0x8000_0000 } else { 0 } | if pin_like { 0x4000_0000 } else { 0 };
        unsafe {
            let _ = PostMessageW(HWND(hk as *mut _), WM_BQ_RESULT, WPARAM(ok as usize), LPARAM(l));
        }
    });
}
/// Repouso (menu da Apple, tela de bloqueio, Ilha). GitHub #23: "clico e não acontece nada". O SetSuspendState sem o
/// privilégio de desligar (SeShutdownPrivilege, ligado só no Desligar/Reiniciar) falha calado, e nos notebooks com
/// Modern Standby (sem o S3) ele não faz nada mesmo com o privilégio. Agora liga o privilégio, usa o S3 quando o PC tem,
/// e senão (ou se falhar) desliga a tela, que é como esses PCs entram em espera.
pub fn repousar() {
    unsafe {
        let mut tok = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut tok).is_ok() {
            let mut tp = TOKEN_PRIVILEGES { PrivilegeCount: 1, ..Default::default() };
            let _ = LookupPrivilegeValueW(None, SE_SHUTDOWN_NAME, &mut tp.Privileges[0].Luid);
            tp.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
            let _ = AdjustTokenPrivileges(tok, false, Some(&tp), 0, None, None);
            let _ = CloseHandle(tok);
        }
        let mut cap = SYSTEM_POWER_CAPABILITIES::default();
        let tem = GetPwrCapabilities(&mut cap).as_bool();
        let (s3, aoac) = (tem && cap.SystemS3.as_bool(), tem && cap.AoAc.as_bool());
        if s3 && !aoac {
            log!("repouso: S3");
            if SetSuspendState(false, false, false).as_bool() {
                return;
            }
            log!("repouso: SetSuspendState falhou ({:?}); desligando a tela", GetLastError());
        } else {
            log!("repouso: sem S3 (Modern Standby {aoac}); desligando a tela");
        }
        let _ = PostMessageW(HWND_BROADCAST, WM_SYSCOMMAND, WPARAM(SC_MONITORPOWER as usize), LPARAM(2));
    }
}
fn power(i: i32) {
    s().menu_open = false;
    unsafe {
        if i == 0 {
            log!("bloqueio: suspender");
            repousar();
            return;
        }
        let mut tok = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut tok).is_ok() {
            let mut tp = TOKEN_PRIVILEGES { PrivilegeCount: 1, ..Default::default() };
            let _ = LookupPrivilegeValueW(None, SE_SHUTDOWN_NAME, &mut tp.Privileges[0].Luid);
            tp.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
            let _ = AdjustTokenPrivileges(tok, false, Some(&tp), 0, None, None);
            let _ = CloseHandle(tok);
        }
        log!("bloqueio: {}", if i == 1 { "reiniciar" } else { "desligar" });
        let _ = ExitWindowsEx(if i == 1 { EWX_REBOOT } else { EWX_SHUTDOWN | EWX_POWEROFF }, SHTDN_REASON_MAJOR_OTHER | SHTDN_REASON_FLAG_PLANNED);
    }
}
fn menu_hit(x: f32, y: f32) -> i32 {
    let st = s();
    if !st.menu_open || x < st.menu_rc.left || x > st.menu_rc.right {
        return -1;
    }
    let i = ((y - st.menu_rc.top - 5.0) / 22.0) as i32;
    if y >= st.menu_rc.top + 5.0 && (0..3).contains(&i) {
        i
    } else {
        -1
    }
}
unsafe extern "system" fn proc_(h: HWND, m: u32, w_: WPARAM, l: LPARAM) -> LRESULT {
    let st = s();
    let me = st.mons.iter().position(|x| x.h == h);
    let primary = me.is_some_and(|i| st.mons[i].primary);
    match m {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(h, &mut ps);
            let _ = EndPaint(h, &ps);
            paint_all();
            LRESULT(0)
        }
        WM_BQ_FRAME => {
            ui::frame_ack(h, WM_BQ_FRAME);
            let t = anim::now() - st.phase_at;
            if phase() == UNLOCKING && t >= OUT_MS {
                finish();
                return LRESULT(0);
            }
            if phase() == LOCKING && t >= IN_MS + 200.0 {
                PHASE.store(LOCKED, Ordering::SeqCst);
                st.phase_at = anim::now();
            }
            paint_all();
            LRESULT(0)
        }
        WM_TIMER => {
            if w_.0 == 1 && (phase() == LOCKED || phase() == LOCKING) {
                assert_top(true);
            }
            if w_.0 == 2 && st.wait_until != 0 && GetTickCount64() >= st.wait_until {
                st.wait_until = 0;
                st.msg.clear();
            }
            LRESULT(0)
        }
        WM_BQ_RESULT => {
            st.checking = false;
            let (err, had_text, pin_like) = ((l.0 & 0x3FFF_FFFF) as u32, l.0 & 0x8000_0000 != 0, l.0 & 0x4000_0000 != 0);
            if w_.0 != 0 {
                unlock("senha");
                return LRESULT(0);
            }
            if err == ERROR_LOGON_FAILURE_ && pin_like && HELLO_OK.load(Ordering::SeqCst) && !HELLO_BUSY.load(Ordering::SeqCst) {
                log!("bloqueio: não era a senha e parece um PIN: Windows Hello");
                st.msg = tr("Para usar o PIN, confirme no Windows Hello.");
                start_hello(h);
                paint_all();
                return LRESULT(0);
            }
            if err == ERROR_LOGON_FAILURE_ || (err == ERROR_ACCOUNT_RESTRICTION_ && !had_text) {
                log!("bloqueio: senha incorreta");
                fail();
                return LRESULT(0);
            }
            if err == ERROR_ACCOUNT_LOCKED_OUT_ {
                log!("bloqueio: conta travada pelo Windows (1909)");
                st.shake_at = anim::now();
                st.msg = tr("O Windows travou a conta por tentativas. Use Ctrl\u{2060}+\u{2060}Alt\u{2060}+\u{2060}Del → Bloquear e o PIN.");
                return LRESULT(0);
            }
            // issue #78 (segurança): qualquer outro erro do LogonUserW (sem servidor de logon, conta desativada, tipo de
            // logon não permitido...) destravava "para não travar": a tela abria sem o Windows confirmar a senha. Agora fica
            // travada (falha fechada): o campo treme e mostra o erro; o Windows Hello continua valendo, e Ctrl+Alt+Del →
            // Bloquear é a saída do Windows. Não conta para a espera das senhas erradas.
            log!("bloqueio: LogonUserW falhou com {err} (não é senha errada): continua travado");
            st.shake_at = anim::now();
            st.msg = comum::cf!(tr("O Windows não confirmou a senha (erro %lu). Tente de novo ou use Ctrl\u{2060}+\u{2060}Alt\u{2060}+\u{2060}Del → Bloquear."), err);
            if HELLO_OK.load(Ordering::SeqCst) && !HELLO_BUSY.load(Ordering::SeqCst) {
                start_hello(h);
            }
            paint_all();
            LRESULT(0)
        }
        WM_BQ_HELLO => {
            HELLO_BUSY.store(false, Ordering::SeqCst);
            if w_.0 != 0 {
                unlock("Windows Hello");
            } else {
                assert_top(true);
            }
            LRESULT(0)
        }
        WM_CLOSE | WM_SYSCHAR => LRESULT(0),
        WM_SYSCOMMAND if (w_.0 & 0xFFF0) as u32 == SC_CLOSE || (w_.0 & 0xFFF0) as u32 == SC_KEYMENU => LRESULT(0),
        WM_SETCURSOR => {
            SetCursor(LoadCursorW(None, IDC_ARROW).unwrap_or_default());
            LRESULT(1)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_ACTIVATE as isize),
        WM_MOUSEMOVE => {
            if primary && st.menu_open {
                let k = ui::scale(h);
                let hv = menu_hit(get_x_lparam(l) as f32 / k, get_y_lparam(l) as f32 / k);
                if hv != st.menu_hover {
                    st.menu_hover = hv;
                    paint_all();
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            if !primary {
                let p = primary_h();
                if !p.0.is_null() {
                    let _ = SetForegroundWindow(p);
                }
                return LRESULT(0);
            }
            let k = ui::scale(h);
            let (x, y) = (get_x_lparam(l) as f32 / k, get_y_lparam(l) as f32 / k);
            if st.menu_open {
                let i = menu_hit(x, y);
                st.menu_open = false;
                if i >= 0 {
                    power(i);
                }
                paint_all();
                return LRESULT(0);
            }
            if x >= st.power_rc.left && x <= st.power_rc.right && y <= st.power_rc.bottom {
                st.menu_open = true;
                st.menu_hover = -1;
                paint_all();
                return LRESULT(0);
            }
            let mut rc = RECT::default();
            let _ = GetClientRect(h, &mut rc);
            let (cx, _, _, field_top) = geo(rc.right as f32 / k, rc.bottom as f32 / k);
            if !st.pw.is_empty() && (x - (cx + FIELD_W / 2.0 - 11.0)).abs() < 10.0 && (y - (field_top + FIELD_H / 2.0)).abs() < 10.0 {
                submit(h);
            }
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if phase() != LOCKED && phase() != LOCKING {
                return LRESULT(0);
            }
            let vk = VIRTUAL_KEY(w_.0 as u16);
            if st.menu_open && vk == VK_ESCAPE {
                st.menu_open = false;
                paint_all();
                return LRESULT(0);
            }
            if vk == VK_ESCAPE {
                wipe(&mut st.pw);
                paint_all();
            }
            if vk == VK_RETURN {
                submit(h);
            }
            if vk == VK_CAPITAL {
                paint_all();
            }
            LRESULT(0)
        }
        WM_CHAR => {
            if (phase() != LOCKED && phase() != LOCKING) || st.checking || GetTickCount64() < st.wait_until {
                return LRESULT(0);
            }
            let c = w_.0 as u16;
            if c == 8 {
                if let Some(last) = st.pw.last_mut() {
                    std::ptr::write_volatile(last, 0);
                    st.pw.pop();
                }
            } else if c >= 32 && st.pw.len() < 256 {
                st.pw.push(c);
            } else {
                return LRESULT(0);
            }
            if st.fails < 2 && st.wait_until == 0 {
                st.msg.clear();
            }
            st.caret_at = anim::now();
            paint_all();
            LRESULT(0)
        }
        _ => DefWindowProcW(h, m, w_, l),
    }
}
/// janela escondida: desbloqueio do Windows tira a nossa tela; tela apagada trava; mensagem de fora trava
unsafe extern "system" fn ctl_proc(h: HWND, m: u32, w_: WPARAM, l: LPARAM) -> LRESULT {
    let st = s();
    let lock_msg = RegisterWindowMessageW(w!("ShellBloquearTela"));
    if lock_msg != 0 && m == lock_msg {
        match w_.0 {
            9 => {
                if phase() == LOCKED {
                    unlock("teste");
                }
            }
            8 => {
                // teste do chacoalho, sem senha
                if phase() == LOCKED {
                    st.shake_at = anim::now();
                    st.fails += 1;
                    st.msg = if st.fails >= 2 { tr(MSG_ESQUECEU) } else { String::new() };
                }
            }
            _ => lock(),
        }
        return LRESULT(0);
    }
    match m {
        WM_WTSSESSION_CHANGE => {
            if w_.0 as u32 == WTS_SESSION_UNLOCK && (phase() == LOCKED || phase() == LOCKING) {
                unlock("Windows desbloqueado (PIN/senha do Windows)");
            }
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            let ao_apagar = shell::setting("bloqueio_ao_apagar", "1") == "1" && enabled() && phase() == HIDDEN;
            if w_.0 as u32 == PBT_POWERSETTINGCHANGE {
                let ps = l.0 as *const POWERBROADCAST_SETTING;
                if !ps.is_null() && (*ps).PowerSetting == GUID_CONSOLE_DISPLAY_STATE && (*ps).DataLength >= 4 && *((*ps).Data.as_ptr() as *const u32) == 0 && ao_apagar {
                    log!("bloqueio: tela apagou");
                    lock();
                }
            } else if w_.0 as u32 == PBT_APMSUSPEND && ao_apagar {
                log!("bloqueio: suspendendo");
                lock();
            }
            LRESULT(1)
        }
        _ => DefWindowProcW(h, m, w_, l),
    }
}
/// vigia: outro WacOSShell.exe que espera este sair; se sumir sem avisar, apaga a política e, se a tela estava travada,
/// bloqueia o Windows
fn start_watchdog() {
    let st = s();
    if !st.end_event.is_invalid() {
        return;
    }
    unsafe {
        let pid = GetCurrentProcessId();
        st.end_event = CreateEventW(None, true, false, pc(&wz(&format!("ShellBloqueioFim-{pid}")))).unwrap_or_default();
        st.locked_event = CreateEventW(None, true, false, pc(&wz(&format!("ShellBloqueioAtivo-{pid}")))).unwrap_or_default();
        let exe = std::env::current_exe().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
        let mut cmd = wz(&format!("\"{exe}\" --vigia {pid} {}", st.policy_set as i32));
        let si = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, ..Default::default() };
        let mut pi = PROCESS_INFORMATION::default();
        if CreateProcessW(None, PWSTR(cmd.as_mut_ptr()), None, None, false, CREATE_NO_WINDOW, None, None, &si, &mut pi).is_ok() {
            let _ = CloseHandle(pi.hThread);
            let _ = CloseHandle(pi.hProcess);
        }
    }
}
pub fn active() -> bool {
    let p = phase();
    p == LOCKING || p == LOCKED
}
/// a tela de bloqueio do Mac (o C++ também não chama mais: bloquear usa o do Windows)
pub fn create(hi: HINSTANCE) {
    let st = s();
    st.hi = hi;
    unsafe {
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc_), hInstance: hi, lpszClassName: w!("ShellBloqueio"), hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), ..Default::default() });
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(ctl_proc), hInstance: hi, lpszClassName: w!("ShellBloqueioControle"), ..Default::default() });
        st.ctl = CreateWindowExW(WS_EX_TOOLWINDOW, w!("ShellBloqueioControle"), w!(""), WS_POPUP, 0, 0, 0, 0, None, None, hi, None).unwrap_or_default();
        if st.ctl.0.is_null() {
            return;
        }
        apps::ours().push(st.ctl);
        let _ = ChangeWindowMessageFilterEx(st.ctl, RegisterWindowMessageW(w!("ShellBloquearTela")), MSGFLT_ALLOW, None);
        let _ = WTSRegisterSessionNotification(st.ctl, NOTIFY_FOR_THIS_SESSION);
        let _ = RegisterPowerSettingNotification(HANDLE(st.ctl.0), &GUID_CONSOLE_DISPLAY_STATE, DEVICE_NOTIFY_WINDOW_HANDLE);
    }
    std::thread::spawn(|| {
        // Windows Hello disponível? (PIN, rosto ou digital configurados)
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let ok = UserConsentVerifier::CheckAvailabilityAsync().and_then(|a| a.get()).is_ok_and(|v| v == UserConsentVerifierAvailability::Available);
        HELLO_OK.store(ok, Ordering::SeqCst);
    });
    if !st.preview && enabled() && shell::setting("tecla_windows_launchpad", "1") == "1" && shell::setting("bloqueio_winl", "1") != "0" {
        unsafe {
            let mut cur = 0u32;
            let mut cb = 4u32;
            let already = RegGetValueW(HKEY_CURRENT_USER, POL_KEY, w!("DisableLockWorkstation"), RRF_RT_REG_DWORD, None, Some(&mut cur as *mut _ as *mut _), Some(&mut cb)).is_ok() && cur == 1;
            let one = 1u32.to_le_bytes();
            if !already && RegSetKeyValueW(HKEY_CURRENT_USER, POL_KEY, w!("DisableLockWorkstation"), REG_DWORD.0, Some(one.as_ptr() as *const _), 4).is_ok() {
                st.policy_set = true;
            }
            log!("bloqueio: Win+L para o Shell (DisableLockWorkstation {})", if st.policy_set { "ligada enquanto o Shell roda" } else if already { "já estava ligada" } else { "ERRO ao ligar" });
        }
    }
    if !st.preview {
        start_watchdog();
    }
    log!("bloqueio: pronto ({})", if enabled() { "ligado" } else { "desligado: Win+L vai para o Windows" });
}
unsafe extern "system" fn mon_cb(hm: HMONITOR, _: HDC, _: *mut RECT, _: LPARAM) -> BOOL {
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = GetMonitorInfoW(hm, &mut mi);
    s().mons.push(Mon { r: mi.rcMonitor, primary: mi.dwFlags & MONITORINFOF_PRIMARY != 0, ..Default::default() });
    TRUE
}
/// bloquear: a tela de bloqueio do WacOS saiu (21/11/2026, a pedido do usuário): sem ela criada (create), o bloqueio do
/// Windows
pub fn lock() {
    let st = s();
    if st.hi.is_invalid() || !enabled() {
        lock_windows();
        return;
    }
    if active() {
        return;
    }
    if phase() == UNLOCKING {
        finish();
    }
    load_user();
    wipe(&mut st.pw);
    st.checking = false;
    st.menu_open = false;
    st.msg.clear();
    st.shake_at = -1e9;
    st.mons.clear();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(mon_cb), LPARAM(0));
    }
    let Some(dc) = ui::gpu() else {
        lock_windows();
        return;
    };
    for m in st.mons.iter_mut() {
        unsafe {
            m.h = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP, w!("ShellBloqueio"), w!("Tela de Bloqueio"), WS_POPUP, m.r.left, m.r.top, m.r.right - m.r.left, m.r.bottom - m.r.top, None, None, st.hi, None).unwrap_or_default();
        }
        if m.h.0.is_null() {
            continue;
        }
        apps::ours().push(m.h);
        m.s.hwnd = m.h;
        let k = ui::scale(m.h);
        build_bitmaps(&dc, m, k);
    }
    let p = primary_h();
    if p.0.is_null() {
        log!("bloqueio: erro criando a janela; usando o bloqueio do Windows");
        for m in st.mons.iter_mut() {
            free_mon(m);
        }
        st.mons.clear();
        lock_windows();
        return;
    }
    PHASE.store(LOCKING, Ordering::SeqCst);
    st.phase_at = anim::now();
    st.caret_at = st.phase_at;
    if !st.preview {
        unsafe {
            if !st.locked_event.is_invalid() {
                let _ = SetEvent(st.locked_event);
            }
        }
        dock::set_fullscreen(true);
        menubar::set_fullscreen(true, HMONITOR::default(), HWND::default());
    }
    paint_all();
    unsafe {
        for m in &st.mons {
            if !m.h.0.is_null() {
                let _ = ShowWindow(m.h, if m.primary { SW_SHOW } else { SW_SHOWNOACTIVATE });
            }
        }
        assert_top(true);
        SetTimer(p, 1, 250, None);
        SetTimer(p, 2, 1000, None);
    }
    ui::frame_clock(p, WM_BQ_FRAME, true);
    log!("bloqueio: tela travada ({} monitor(es))", st.mons.len());
}
/// saiu/caiu com a tela travada: o Windows bloqueia de verdade (e a política sai)
pub fn fallback() {
    if active() {
        log!("bloqueio: o Shell saiu com a tela travada: bloqueando o Windows");
        lock_windows();
    } else if s().policy_set {
        policy_off();
        s().policy_set = false;
    }
}
/// Shell saindo: o Win+L volta para o Windows e o vigia é dispensado
pub fn stop() {
    let st = s();
    if st.policy_set {
        policy_off();
        st.policy_set = false;
        log!("bloqueio: DisableLockWorkstation apagada");
    }
    unsafe {
        if !st.end_event.is_invalid() {
            let _ = SetEvent(st.end_event);
        }
    }
}
/// --vigia <pid> <política>: espera o Shell sair; sumiu sem avisar → apaga a política e, com a tela travada, bloqueia
pub fn watchdog(args: &[String]) -> bool {
    let Some(i) = args.iter().position(|a| a == "--vigia") else { return false };
    let pid: u32 = args.get(i + 1).and_then(|x| x.parse().ok()).unwrap_or(0);
    let pol = args.get(i + 2).is_some_and(|x| x == "1");
    unsafe {
        let proc_ = OpenProcess(PROCESS_SYNCHRONIZE, false, pid).ok();
        let ev = OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, pc(&wz(&format!("ShellBloqueioFim-{pid}")))).ok();
        let locked = OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, pc(&wz(&format!("ShellBloqueioAtivo-{pid}")))).ok();
        if let (Some(p), Some(e)) = (proc_, ev) {
            if WaitForMultipleObjects(&[e, p], false, INFINITE) == WAIT_EVENT(WAIT_OBJECT_0.0 + 1) && WaitForSingleObject(e, 0) != WAIT_OBJECT_0 {
                // o Shell sumiu sem avisar: o Win+L volta para o Windows; se a tela estava travada, bloqueia de verdade
                if pol {
                    policy_off();
                }
                if locked.is_some_and(|l| WaitForSingleObject(l, 0) == WAIT_OBJECT_0) {
                    lock_windows();
                }
            }
        } else if pol {
            policy_off();
        }
        for h in [proc_, ev, locked].into_iter().flatten() {
            let _ = CloseHandle(h);
        }
    }
    true
}
/// --senha-bloqueio: define a senha própria da tela (só o resumo é gravado); sem janela própria aqui, pela linha de
/// comando: --senha-bloqueio=<senha> grava, --senha-bloqueio= remove
pub fn set_password_cli(arg: &str) -> i32 {
    if arg.is_empty() {
        let _ = std::fs::remove_file(pass_file());
        return 0;
    }
    let mut pw: Vec<u16> = arg.encode_utf16().collect();
    let ok = save_own_password(&pw);
    wipe(&mut pw);
    if ok {
        0
    } else {
        1
    }
}
/// modo foto: a tela de bloqueio no monitor principal (`modo`: "" vazio, "senha" com 8 bolinhas, "erro" chacoalhando)
pub fn foto(tela_w: f32, tela_h: f32, modo: &str) {
    let st = s();
    st.preview = true;
    load_user();
    let k = ui::foto_scale();
    let (w_, h) = ((tela_w * k) as i32, (tela_h * k) as i32);
    let Some(f) = ui::foto() else { return };
    let mut m = Mon { r: RECT { left: 0, top: 0, right: w_, bottom: h }, primary: true, ..Default::default() };
    // os bitmaps no mesmo dispositivo da foto
    build_bitmaps(&f.dc, &mut m, 1.0);
    PHASE.store(LOCKED, Ordering::SeqCst);
    let now = anim::now();
    st.phase_at = now - 2000.0;
    st.caret_at = now;
    if modo == "senha" {
        st.pw = vec![b'x' as u16; 8];
    } else if modo == "erro" {
        st.shake_at = now - 120.0;
        st.fails = 2;
        st.msg = tr(MSG_ESQUECEU);
    }
    m.s.foto_pos = (0.0, 0.0);
    if let Some(dc) = ui::gpu_begin(&mut m.s, w_, h, k) {
        unsafe { draw(&dc, &m, tela_w, tela_h, now) };
        ui::gpu_end(&mut m.s);
    }
    wipe(&mut st.pw);
    PHASE.store(HIDDEN, Ordering::SeqCst);
}
