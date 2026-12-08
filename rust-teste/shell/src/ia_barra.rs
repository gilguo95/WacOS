//! O painel de Uso de Agentes de IA da barra de menus (modelado no clima_barra.rs):
//! clicar no item da barra abre, logo abaixo dele, um painel de vidro (Liquid Glass / acrílico)
//! com os cartões de cada agente ativo (ícone, barras de progresso por janela 5h/wk/mo, métricas,
//! porcentagem e contagem para reinício), botão de atualizar e atalho para os Ajustes da Barra de Menus.
#![allow(dead_code)]

use comum::windows::core::*;
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::Graphics::Direct2D::Common::*;
use comum::windows::Win32::Graphics::Direct2D::*;
use comum::windows::Win32::Graphics::DirectWrite::*;
use comum::windows::Win32::Graphics::Dwm::*;
use comum::windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use comum::windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY, PAINTSTRUCT,
};
use comum::windows::Win32::System::SystemInformation::GetTickCount;
use comum::windows::Win32::UI::Controls::WM_MOUSELEAVE;
use comum::windows::Win32::UI::Input::KeyboardAndMouse::*;
use comum::windows::Win32::UI::WindowsAndMessaging::*;
use comum::*;

use crate::{anim, apps, backdrop, barraicones, ia_uso, liquid, menubar, shell, ui};

const LARG: f32 = 340.0;
const PAD: f32 = 14.0;
const TOPO_H: f32 = 46.0;
const AGENT_HDR_H: f32 = 28.0;
const RING_ROW_H: f32 = 36.0;
const RING_ROW_RST_H: f32 = 48.0;
const AGENT_PAD_B: f32 = 8.0;
const BOTAO_H: f32 = 34.0;
const WM_IA_FRAME: u32 = WM_APP + 91;

#[derive(Clone, Copy, PartialEq)]
enum Alvo {
    Atualizar,
    Ajustes,
}

#[derive(Default)]
struct S {
    wnd: HWND,
    back: HWND,
    s: ui::GpuSurface,
    glass: bool,
    open: bool,
    open_at: f64,
    closed_at: u32,
    hover: Option<Alvo>,
    hits: Vec<(Alvo, RectF)>,
    groups: Vec<ia_uso::AgentGroup>,
}

static SS: Global<Option<S>> = Global::new(None);
fn s() -> &'static mut S {
    SS.get().get_or_insert_with(S::default)
}

struct Pal {
    tint: Cor,
    text: Cor,
    text2: Cor,
    sep: Cor,
    hover: Cor,
    track: Cor,
    pill_bg: Cor,
    accent: Cor,
}

fn colors() -> Pal {
    if ui::dark() {
        return Pal {
            tint: col(0.13, 0.13, 0.15, 0.46),
            text: col(1.0, 1.0, 1.0, 0.95),
            text2: col(1.0, 1.0, 1.0, 0.60),
            sep: col(1.0, 1.0, 1.0, 0.18),
            hover: col(1.0, 1.0, 1.0, 0.10),
            track: col(1.0, 1.0, 1.0, 0.14),
            pill_bg: col(1.0, 1.0, 1.0, 0.12),
            accent: col(0.04, 0.52, 1.0, 1.0),
        };
    }
    Pal {
        tint: if liquid::on() { col(1.0, 1.0, 1.0, 0.62) } else { col(0.97, 0.97, 0.98, 0.66) },
        text: col(0.0, 0.0, 0.0, 0.86),
        text2: col(0.0, 0.0, 0.0, 0.50),
        sep: col(0.0, 0.0, 0.0, 0.10),
        hover: col(0.0, 0.0, 0.0, 0.07),
        track: col(0.0, 0.0, 0.0, 0.09),
        pill_bg: col(0.0, 0.0, 0.0, 0.06),
        accent: col(0.0, 0.48, 1.0, 1.0),
    }
}

fn raio() -> f32 {
    if liquid::on() { 14.0 } else { 12.0 }
}

fn altura() -> f32 {
    let st = s();
    let body: f32 = if st.groups.is_empty() {
        44.0
    } else {
        st.groups
            .iter()
            .map(|g| {
                let rh: f32 = g.rings.iter().map(|r| if r.reset_text.is_some() { RING_ROW_RST_H } else { RING_ROW_H }).sum();
                AGENT_HDR_H + rh + AGENT_PAD_B
            })
            .sum()
    };
    TOPO_H + body + BOTAO_H
}

fn sc() -> f32 {
    ui::scale(s().wnd)
}

unsafe fn text(dc: &ID2D1DeviceContext, br: &ID2D1SolidColorBrush, t: &str, r: RectF, tf: &IDWriteTextFormat, c: Cor) {
    br.SetColor(&c);
    dc.DrawText(&w(t), tf, &r, br, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
}

fn layer(dc: &ID2D1DeviceContext, op: f32) {
    let lp = D2D1_LAYER_PARAMETERS1 {
        contentBounds: rf(-1e7, -1e7, 1e7, 1e7),
        geometricMask: std::mem::ManuallyDrop::new(None),
        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        maskTransform: mat::ident(),
        opacity: op,
        opacityBrush: std::mem::ManuallyDrop::new(None),
        layerOptions: D2D1_LAYER_OPTIONS1_NONE,
    };
    unsafe { dc.PushLayer(&lp, None) };
}

fn bar_color(frac: f32, accent: Cor) -> Cor {
    if frac >= 0.95 {
        col(1.0, 0.27, 0.23, 1.0)
    } else if frac >= 0.80 {
        col(1.0, 0.62, 0.04, 1.0)
    } else {
        accent
    }
}

unsafe fn paint_on(dc: &ID2D1DeviceContext, fade: f32) {
    let st = s();
    let (mw, h, r) = (LARG, altura(), raio());
    let p = colors();
    let dark = ui::dark();
    let Ok(br) = dc.CreateSolidColorBrush(&p.text, None) else { return };
    let rt: ID2D1RenderTarget = dc.cast().unwrap();
    let all = rf(0.0, 0.0, mw, h);
    layer(dc, fade);

    if !st.glass {
        br.SetColor(&if dark { col(0.17, 0.17, 0.18, 0.85) } else { col(0.965, 0.965, 0.965, 0.88) });
        dc.FillRoundedRectangle(&rr(all, r, r), &br);
    }
    if liquid::on() {
        liquid::rim0(&rt, all, r, dark);
    } else {
        br.SetColor(&if dark { col(0.0, 0.0, 0.0, 0.45) } else { col(0.0, 0.0, 0.0, 0.12) });
        dc.DrawRoundedRectangle(&rr(rf(0.5, 0.5, mw - 0.5, h - 0.5), r, r), &br, 1.0, None);
        br.SetColor(&if dark { col(1.0, 1.0, 1.0, 0.14) } else { col(1.0, 1.0, 1.0, 0.5) });
        dc.DrawRoundedRectangle(&rr(rf(1.5, 1.5, mw - 1.5, h - 1.5), r - 1.0, r - 1.0), &br, 1.0, None);
    }

    st.hits.clear();
    let k = sc();
    let px = 1.0 / k;
    let sep = |y: f32| {
        br.SetColor(&p.sep);
        dc.FillRectangle(&rf(10.0, y, mw - 10.0, y + px), &br);
    };

    let left = DWRITE_TEXT_ALIGNMENT_LEADING;
    let right = DWRITE_TEXT_ALIGNMENT_TRAILING;
    let center = DWRITE_TEXT_ALIGNMENT_CENTER;

    // Cabeçalho: título + subtítulo + botão de atualizar
    text(dc, &br, &tr("Uso de Agentes de IA"), rf(PAD, 8.0, mw - 46.0, 26.0), &ui::format(13.5, DWRITE_FONT_WEIGHT_BOLD, false, left), p.text);
    text(dc, &br, &tr("Arquivos locais (cache e logs)"), rf(PAD, 25.0, mw - 46.0, 40.0), &ui::format(10.5, DWRITE_FONT_WEIGHT_NORMAL, false, left), p.text2);

    let ref_r = rf(mw - PAD - 24.0, 11.0, mw - PAD, 35.0);
    if st.hover == Some(Alvo::Atualizar) {
        br.SetColor(&p.hover);
        dc.FillEllipse(&ell(pt((ref_r.left + ref_r.right) * 0.5, (ref_r.top + ref_r.bottom) * 0.5), 12.0, 12.0), &br);
    }
    text(dc, &br, "↻", ref_r, &ui::format(14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, false, center), p.text2);
    st.hits.push((Alvo::Atualizar, ref_r));

    let mut y = TOPO_H;
    sep(y);

    let tf_agent = ui::format(12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, false, left);
    let tf_plan = ui::format(9.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, false, center);
    let tf_price = ui::format(10.5, DWRITE_FONT_WEIGHT_NORMAL, false, right);
    let tf_badge = ui::format(10.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, false, center);
    let tf_metric = ui::format(11.0, DWRITE_FONT_WEIGHT_NORMAL, false, left);
    let tf_pct = ui::format(12.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, false, right);
    let tf_sub = ui::format(10.5, DWRITE_FONT_WEIGHT_NORMAL, false, right);
    let modo = ia_uso::current_modo();
    let ipx = (15.0 * k).round().max(12.0) as u32;

    if st.groups.is_empty() {
        text(dc, &br, &tr("Sem dados locais"), rf(PAD, y, mw - PAD, y + 44.0), &tf_metric, p.text2);
        y += 44.0;
    } else {
        for (gi, g) in st.groups.iter().enumerate() {
            if gi > 0 {
                sep(y);
            }
            // Linha de cabeçalho do agente: ícone + nome + tag do plano + preço da assinatura à direita
            let hy = y + 6.0;
            if let Some(pxs) = barraicones::builtin_slug_pixels(g.slug, ipx, dark) {
                let bp = D2D1_BITMAP_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                };
                if let Ok(bmp) = rt.CreateBitmap(D2D_SIZE_U { width: ipx, height: ipx }, Some(pxs.as_ptr() as *const _), ipx * 4, &bp) {
                    rt.DrawBitmap(&bmp, Some(&rf(PAD, hy + 2.0, PAD + 15.0, hy + 17.0)), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                }
            }
            let name_x = PAD + 21.0;
            let name_w = ui::text_width(&tf_agent, g.nome);
            let price_w = g.price.as_deref().map(|pr| ui::text_width(&tf_price, pr) + 8.0).unwrap_or(0.0);
            text(dc, &br, g.nome, rf(name_x, hy, mw - PAD - price_w, hy + 19.0), &tf_agent, p.text);

            // Tag do plano logo após o nome do agente
            if let Some(ref plan) = g.plan {
                let tag_x = name_x + name_w + 6.0;
                let max_tag_w = (mw - PAD - price_w - tag_x - 4.0).max(0.0);
                let tag_w = (ui::text_width(&tf_plan, plan) + 10.0).min(max_tag_w);
                if tag_w >= 24.0 {
                    let tag_r = rf(tag_x, hy + 2.0, tag_x + tag_w, hy + 17.0);
                    br.SetColor(&if dark { col(0.04, 0.52, 1.0, 0.22) } else { col(0.0, 0.48, 1.0, 0.11) });
                    dc.FillRoundedRectangle(&rr(tag_r, 4.5, 4.5), &br);
                    let tag_fg = if dark { col(0.45, 0.76, 1.0, 1.0) } else { col(0.0, 0.42, 0.88, 1.0) };
                    text(dc, &br, plan, tag_r, &tf_plan, tag_fg);
                }
            }

            // Preço mensal da assinatura à direita
            if let Some(ref price) = g.price {
                text(dc, &br, price, rf(mw - PAD - price_w, hy + 1.0, mw - PAD, hy + 18.0), &tf_price, p.text2);
            }
            y += AGENT_HDR_H;

            // Linhas de cada janela (5h / Week / Month)
            for ring in &g.rings {
                // Pílula do período (5h / Week / Month)
                let pill_w = if ring.title.len() <= 2 { 28.0 } else { 44.0 };
                let pill = rf(PAD, y + 2.0, PAD + pill_w, y + 17.0);
                br.SetColor(&p.pill_bg);
                dc.FillRoundedRectangle(&rr(pill, 4.5, 4.5), &br);
                text(dc, &br, ring.title, pill, &tf_badge, p.text);

                // Métrica (tokens / requisições)
                text(dc, &br, &ring.metric_text, rf(PAD + pill_w + 6.0, y + 1.0, mw - PAD - 56.0, y + 18.0), &tf_metric, p.text2);

                // Porcentagem à direita (respeitando o modo usado / restante; alerta se usado >= 80%)
                let used = ring.fraction.unwrap_or(0.0).clamp(0.0, 1.0);
                let disp = match modo {
                    ia_uso::Modo::Usado => used,
                    ia_uso::Modo::Restante => (1.0 - used).clamp(0.0, 1.0),
                };
                let pct_str = match ring.fraction {
                    Some(_) => format!("{}%", (disp * 100.0).round() as u32),
                    None => "–".to_string(),
                };
                let pct_col = if used >= 0.80 { bar_color(used, p.accent) } else { p.text };
                text(dc, &br, &pct_str, rf(mw - PAD - 90.0, y, mw - PAD, y + 18.0), &tf_pct, pct_col);

                // Barra de progresso horizontal (6 pt de altura)
                let bar_y = y + 22.0;
                let bar_h = 6.0;
                let bar_r = rf(PAD, bar_y, mw - PAD, bar_y + bar_h);
                br.SetColor(&p.track);
                dc.FillRoundedRectangle(&rr(bar_r, 3.0, 3.0), &br);

                if ring.fraction.is_some() && disp > 0.005 {
                    let fw = ((bar_r.right - bar_r.left) * disp).max(bar_h);
                    br.SetColor(&bar_color(used, p.accent));
                    dc.FillRoundedRectangle(&rr(rf(bar_r.left, bar_y, bar_r.left + fw, bar_y + bar_h), 3.0, 3.0), &br);
                }

                // Contagem de reinício (quando disponível)
                if let Some(ref rst) = ring.reset_text {
                    text(dc, &br, rst, rf(PAD, bar_y + 8.0, mw - PAD, bar_y + 21.0), &tf_sub, p.text2);
                    y += RING_ROW_RST_H;
                } else {
                    y += RING_ROW_H;
                }
            }
            y += AGENT_PAD_B;
        }
    }

    sep(y);
    let bt = rf(5.0, y + 5.0, mw - 5.0, y + 29.0);
    if st.hover == Some(Alvo::Ajustes) {
        br.SetColor(&p.hover);
        dc.FillRoundedRectangle(&rr(bt, 6.0, 6.0), &br);
    }
    text(dc, &br, &tr("Ajustes da Barra de Menus…"), rf(PAD, bt.top, mw - PAD, bt.bottom), &ui::format(13.0, DWRITE_FONT_WEIGHT_MEDIUM, false, left), p.text);
    st.hits.push((Alvo::Ajustes, bt));

    dc.PopLayer();
}

fn paint() {
    let st = s();
    if !st.open {
        return;
    }
    let k = sc();
    let (wpx, hpx) = ((LARG * k).round() as i32, (altura() * k).round() as i32);
    let mo = anim::panel_in(anim::now() - st.open_at);
    let Some(dc) = ui::gpu_begin(&mut st.s, wpx, hpx, k) else { return };
    unsafe { paint_on(&dc, mo.fade) };
    ui::gpu_end(&mut st.s);
    ui::gpu_scale(&st.s, mo.scale, wpx as f32 / 2.0, 0.0);
    if st.glass {
        let tint = colors().tint;
        if liquid::on() && backdrop::real() {
            backdrop::set_pieces(
                st.back,
                wpx as f32,
                hpx as f32,
                &[backdrop::Piece { r: rf(0.0, 0.0, wpx as f32, hpx as f32), radius: raio() * k, ..Default::default() }],
                tint,
                16.0,
            );
        } else {
            backdrop::set(st.back, wpx as f32, hpx as f32, raio() * k, tint);
        }
        backdrop::fade(st.back, mo.fade, mo.scale, wpx as f32 / 2.0, 0.0);
    }
}

fn fechar() {
    let st = s();
    if !st.open {
        return;
    }
    st.open = false;
    st.closed_at = unsafe { GetTickCount() };
    st.hover = None;
    ui::frame_clock(st.wnd, WM_IA_FRAME, false);
    unsafe {
        let _ = ShowWindow(st.wnd, SW_HIDE);
        let _ = ShowWindow(st.back, SW_HIDE);
    }
    menubar::sound_changed(false);
}

fn alvo_em(x: f32, y: f32) -> Option<Alvo> {
    s().hits.iter().rev().find(|(_, r)| in_rect(r, x, y)).map(|h| h.0)
}

unsafe extern "system" fn proc_(h: HWND, m: u32, w_: WPARAM, l: LPARAM) -> LRESULT {
    let st = s();
    let k = ui::scale(h);
    let (px, py) = (get_x_lparam(l) as f32 / k, get_y_lparam(l) as f32 / k);
    match m {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(h, &mut ps);
            let _ = EndPaint(h, &ps);
            paint();
            LRESULT(0)
        }
        WM_IA_FRAME => {
            ui::frame_ack(h, WM_IA_FRAME);
            paint();
            if anim::panel_in(anim::now() - st.open_at).done {
                ui::frame_clock(h, WM_IA_FRAME, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            match alvo_em(px, py) {
                Some(Alvo::Atualizar) => {
                    ia_uso::force_refresh();
                    st.groups = ia_uso::groups_for_bar();
                    paint();
                }
                Some(Alvo::Ajustes) => {
                    fechar();
                    shell::open_settings("central");
                }
                None => {}
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let mut t = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: h,
                dwHoverTime: 0,
            };
            let _ = TrackMouseEvent(&mut t);
            let hv = alvo_em(px, py);
            if hv != st.hover {
                st.hover = hv;
                paint();
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if st.hover.is_some() {
                st.hover = None;
                paint();
            }
            LRESULT(0)
        }
        WM_TIMER => {
            let _ = crate::win_painel::timer(h, w_.0);
            LRESULT(0)
        }
        WM_SYSKEYDOWN if crate::win_painel::tecla(h, w_.0 as u16, fechar) => LRESULT(0),
        WM_KEYDOWN => {
            let vk = VIRTUAL_KEY(w_.0 as u16);
            if crate::win_painel::tecla(h, vk.0, fechar) {
            } else if vk == VK_ESCAPE {
                fechar();
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if loword(w_.0) == WA_INACTIVE && !crate::win_painel::segurando() {
                fechar();
            }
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
    let st = s();
    unsafe {
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(proc_),
            hInstance: hi,
            lpszClassName: w!("ShellIaPainel"),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        });
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(back_proc),
            hInstance: hi,
            lpszClassName: w!("ShellIaFundo"),
            ..Default::default()
        });
        st.wnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
            w!("ShellIaPainel"),
            w!("AI Usage"),
            WS_POPUP,
            0, 0, 10, 10,
            None, None, hi, None,
        )
        .unwrap_or_default();
        st.back = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_NOREDIRECTIONBITMAP,
            w!("ShellIaFundo"),
            w!(""),
            WS_POPUP,
            0, 0, 10, 10,
            None, None, hi, None,
        )
        .unwrap_or_default();
        if st.wnd.0.is_null() || st.back.0.is_null() {
            return false;
        }
        st.glass = backdrop::attach(st.back);
        let mut corner: u32 = 1;
        if !st.glass {
            let _ = DestroyWindow(st.back);
            st.back = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                w!("ShellIaFundo"),
                w!(""),
                WS_POPUP,
                0, 0, 10, 10,
                None, None, hi, None,
            )
            .unwrap_or_default();
            corner = 2;
            ui::acrylic(st.back, if ui::dark() { 0x6020_1E1E } else { 0x70F4_F4F4 });
        }
        let c1: u32 = 1;
        let none: u32 = 0xFFFF_FFFE;
        let _ = DwmSetWindowAttribute(st.back, DWMWINDOWATTRIBUTE(33), &corner as *const _ as *const _, 4);
        let _ = DwmSetWindowAttribute(st.wnd, DWMWINDOWATTRIBUTE(33), &c1 as *const _ as *const _, 4);
        let _ = DwmSetWindowAttribute(st.back, DWMWINDOWATTRIBUTE(34), &none as *const _ as *const _, 4);
        let _ = DwmSetWindowAttribute(st.wnd, DWMWINDOWATTRIBUTE(34), &none as *const _ as *const _, 4);
    }
    st.s.hwnd = st.wnd;
    apps::ours().push(st.wnd);
    apps::ours().push(st.back);
    true
}

pub fn is_open() -> bool {
    s().open
}

pub fn refresh_if_open() {
    let st = s();
    if st.open {
        st.groups = ia_uso::groups_for_bar();
        paint();
    }
}

pub fn toggle(item: RECT) {
    let st = s();
    if st.open {
        fechar();
        return;
    }
    if unsafe { GetTickCount() }.wrapping_sub(st.closed_at) < 300 {
        return;
    }
    if st.wnd.0.is_null() {
        shell::open_settings("central");
        return;
    }
    st.groups = ia_uso::groups_for_bar();
    st.open = true;
    st.open_at = anim::now();
    st.hover = None;

    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        let _ = GetMonitorInfoW(MonitorFromPoint(POINT { x: item.left, y: item.bottom }, MONITOR_DEFAULTTOPRIMARY), &mut mi);
    }
    let k = ui::scale(menubar::hwnd());
    let (w_, h) = ((LARG * k).round() as i32, (altura() * k).round() as i32);
    let x = item.left.min(mi.rcMonitor.right - w_ - (5.0 * k) as i32).max(mi.rcMonitor.left + (5.0 * k) as i32);
    let mut y = item.bottom + ((if liquid::on() { 3.0 } else { 1.0 }) * k).round() as i32;
    if menubar::embaixo() {
        y = mi.rcMonitor.top.max(item.top - h - (6.0 * k).round() as i32);
    }
    unsafe {
        let _ = SetWindowPos(st.back, HWND_TOPMOST, x, y, w_, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        let _ = SetWindowPos(st.wnd, HWND_TOPMOST, x, y, w_, h, SWP_SHOWWINDOW);
    }
    paint();
    unsafe {
        let _ = SetForegroundWindow(st.wnd);
        let _ = SetFocus(st.wnd);
    }
    ui::frame_clock(st.wnd, WM_IA_FRAME, true);
    menubar::sound_changed(false);
}
