//! "Novidades do WacOS": a janelinha de boas-vindas do macOS que aparece uma vez depois de atualizar, com uma página
//! por novidade (ícone, título curto e como usar), bolinhas para passar e os botões "Não mostrar de novo" e
//! "Continuar". Aparece sozinha quando o bin\versao.txt muda para uma versão com novidades que a pessoa ainda não viu
//! (novidades_vista= no ajustes.txt); "Não mostrar de novo" grava novidades=0 (as próximas não abrem sozinhas). Dá
//! para abrir de novo no menu da maçã ("Novidades do WacOS") e em Ajustes > Geral ("Novidades desta versão").
//! Foto: --painel=novidades[:página].
#![allow(dead_code)]

use comum::windows::core::*;
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::Graphics::Direct2D::Common::*;
use comum::windows::Win32::Graphics::Direct2D::*;
use comum::windows::Win32::Graphics::DirectWrite::*;
use comum::windows::Win32::Graphics::Dwm::*;
use comum::windows::Win32::Graphics::Gdi::*;
use comum::windows::Win32::UI::Controls::WM_MOUSELEAVE;
use comum::windows::Win32::UI::Input::KeyboardAndMouse::*;
use comum::windows::Win32::UI::WindowsAndMessaging::*;
use comum::*;

use crate::{anim, apps, backdrop, liquid, shell, ui};

/// a versão cujas novidades estão nesta lista (build-63): versões antigas não abrem a janela sozinhas
const CONTEUDO: u32 = 63;
const W: f32 = 460.0;
const H: f32 = 436.0;
const LIGHT_R: f32 = 7.0;
const WM_NV_FRAME: u32 = WM_APP + 190;
const TIMER_AUTO: usize = 1;
/// a troca de página: desliza e cruza (ms)
const TROCA_MS: f64 = 320.0;

struct Item {
    /// símbolo SF (icones\simbolos); "" = o notch da Ilha desenhado aqui
    sym: &'static str,
    cor: (u32, u32),
    titulo: &'static str,
    como: &'static str,
    extra: &'static [&'static str],
}
const ITENS: [Item; 7] = [
    Item { sym: "bolt.fill", cor: (0xFFB340, 0xFF7A1A), titulo: "WacOS agora é 100% Rust", como: "Mais leve e mais estável. A atualização manteve todos os seus ajustes.", extra: &[] },
    Item {
        sym: "",
        cor: (0x3A3A3C, 0x0B0B0C),
        titulo: "Ilha Dinâmica nova",
        como: "Passe o mouse ou clique no notch para abrir o painel.",
        extra: &["Win+J chama o Jarvis.", "Abas: Início, Chat (com histórico), Memória, Timer, Controles (Central estilo Tahoe), Meu PC, Copiado, Vozes e Temas.", "A engrenagem abre os ajustes da Ilha."],
    },
    Item { sym: "waveform", cor: (0xC86DF0, 0x7B3FE4), titulo: "Jarvis", como: "Escolha a IA e a voz no próprio chat.", extra: &["Modo chamada de voz: converse sem digitar.", "Biblioteca de vozes Piper para baixar vozes novas."] },
    Item {
        sym: "dock.rectangle",
        cor: (0x5AC8FA, 0x007AFF),
        titulo: "Dock",
        como: "Passe o mouse num app para ver a prévia das janelas. Ligue em Ajustes > Mesa e Dock.",
        extra: &["Arraste qualquer pasta para o Dock para fixá-la.", "Downloads abre em Leque ou em Grade."],
    },
    Item {
        sym: "folder.fill",
        cor: (0x6CC4FF, 0x1E90FF),
        titulo: "Finder",
        como: "Clique com o botão direito e escolha Novo Arquivo.",
        extra: &["Sempre Abrir Com: escolha o app que abre aquele tipo de arquivo.", "Nas janelas Salvar e Abrir, digite um caminho para ir direto até ele."],
    },
    Item {
        sym: "lock.fill",
        cor: (0x8E8E93, 0x48484A),
        titulo: "Tela de bloqueio do Mac",
        como: "Experimental: ligue em Ajustes > Experimental e leia os avisos antes.",
        extra: &["Saída de emergência: Ctrl+Alt+Shift+W duas vezes na tela de bloqueio.", "O papel de parede dela se troca na mesma página."],
    },
    Item { sym: "checkmark", cor: (0x5FD35F, 0x28A745), titulo: "Correções", como: "Cerca de 30 bugs corrigidos em todo o WacOS.", extra: &[] },
];
const N: usize = ITENS.len();

fn gg() -> bool {
    liquid::golden()
}
fn leo() -> bool {
    liquid::leopard()
}
fn radius() -> f32 {
    if gg() {
        22.0
    } else if liquid::on() {
        18.0
    } else if leo() {
        6.0
    } else {
        12.0
    }
}
fn light_x0() -> f32 {
    if liquid::on() {
        18.0
    } else {
        19.0
    }
}
fn light_y() -> f32 {
    if liquid::on() {
        18.0
    } else {
        16.0
    }
}
/// botões em cápsula no Tahoe e no Golden Gate
fn btn_r(h: f32) -> f32 {
    if liquid::on() {
        h / 2.0
    } else if leo() {
        h / 2.0
    } else {
        6.0
    }
}

struct S {
    wnd: HWND,
    back: HWND,
    glass: bool,
    active: bool,
    s: ui::GpuSurface,
    hover: i32,
    press: i32,
    page: usize,
    from: usize,
    troca_at: f64,
    open_at: f64,
    btn_nao: RectF,
    btn_cont: RectF,
    dots: Vec<RectF>,
    fechando: bool,
    foto: Option<(f32, f32)>,
}
static SS: Global<Option<S>> = Global::new(None);
fn s() -> &'static mut S {
    SS.get().get_or_insert_with(|| S {
        wnd: HWND::default(),
        back: HWND::default(),
        glass: false,
        active: false,
        s: ui::GpuSurface::default(),
        hover: -1,
        press: -1,
        page: 0,
        from: 0,
        troca_at: -1e9,
        open_at: 0.0,
        btn_nao: rf(0.0, 0.0, 0.0, 0.0),
        btn_cont: rf(0.0, 0.0, 0.0, 0.0),
        dots: Vec::new(),
        fechando: false,
        foto: None,
    })
}
fn sc() -> f32 {
    if s().foto.is_some() {
        ui::foto_scale()
    } else {
        ui::scale(s().wnd)
    }
}
fn hexc(c: u32, a: f32) -> Cor {
    col(((c >> 16) & 255) as f32 / 255.0, ((c >> 8) & 255) as f32 / 255.0, (c & 255) as f32 / 255.0, a)
}

// ---------------------------------------------------------------------------
// versão

/// a primeira linha do bin\versao.txt ("build-63"); vazio sem o arquivo (build de teste)
pub fn versao() -> String {
    let p = std::env::current_exe().ok().map(|e| e.with_file_name("versao.txt"));
    let t = p.and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    t.trim_start_matches('\u{feff}').lines().next().unwrap_or("").trim().to_string()
}
fn numero(tag: &str) -> u32 {
    tag.trim().strip_prefix("build-").and_then(|n| n.trim().parse().ok()).unwrap_or(0)
}
/// na partida do Shell: abre sozinha uma vez por versão (com as novidades desta lista e sem o "Não mostrar de novo")
pub fn ao_iniciar() {
    if shell::foto() {
        return;
    }
    let tag = versao();
    if tag.is_empty() {
        return;
    }
    let vista = shell::setting("novidades_vista", "");
    if vista == tag {
        return;
    }
    let abrir = numero(&tag) >= CONTEUDO && numero(&vista) < CONTEUDO && shell::setting("novidades", "1") != "0";
    crate::log!("novidades: versão {tag}, vista '{vista}', abrir: {abrir}");
    if !abrir {
        shell::set_setting("novidades_vista", &tag);
        return;
    }
    // espera a partida assentar (boot, Dock, mesa) antes de aparecer
    unsafe {
        SetTimer(s().wnd, TIMER_AUTO, 3500, None);
    }
}
fn marca_vista() {
    let tag = versao();
    if !tag.is_empty() && !shell::foto() {
        shell::set_setting("novidades_vista", &tag);
    }
}

// ---------------------------------------------------------------------------
// desenho

#[allow(clippy::too_many_arguments)]
unsafe fn text(dc: &ID2D1DeviceContext, br: &ID2D1SolidColorBrush, t: &str, size: f32, wgt: DWRITE_FONT_WEIGHT, al: DWRITE_TEXT_ALIGNMENT, r: RectF, c: Cor, display: bool) {
    let tf = if display { cjk::format(ui::dw(), "SF Pro Display", wgt, DWRITE_FONT_STYLE_NORMAL, size, "pt-br") } else { None }.unwrap_or_else(|| ui::format(size, wgt, false, al));
    let _ = comum::cjk::alinhar(&tf, al);
    let _ = tf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
    let _ = comum::cjk::quebrar(&tf, DWRITE_WORD_WRAPPING_NO_WRAP);
    if let Ok(dots) = ui::dw().CreateEllipsisTrimmingSign(&tf) {
        let tr_ = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
        let _ = tf.SetTrimming(&tr_, &dots);
    }
    let tw = w(t);
    if let Ok(lay) = ui::dw().CreateTextLayout(&tw, &tf, r.right - r.left, r.bottom - r.top) {
        br.SetColor(&c);
        dc.DrawTextLayout(pt(r.left, r.top), &lay, br, D2D1_DRAW_TEXT_OPTIONS_NONE);
    }
}
/// texto que quebra linha a partir de (x, y) com largura `wd`; devolve a altura usada
unsafe fn paragrafo(dc: Option<&ID2D1DeviceContext>, br: &ID2D1SolidColorBrush, t: &str, size: f32, wgt: DWRITE_FONT_WEIGHT, al: DWRITE_TEXT_ALIGNMENT, x: f32, y: f32, wd: f32, c: Cor) -> f32 {
    let tf = ui::format(size, wgt, false, al);
    let _ = tf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
    let _ = comum::cjk::quebrar(&tf, DWRITE_WORD_WRAPPING_WRAP);
    let tw = w(t);
    let Ok(lay) = ui::dw().CreateTextLayout(&tw, &tf, wd, 1000.0) else { return 0.0 };
    let mut m = DWRITE_TEXT_METRICS::default();
    let _ = lay.GetMetrics(&mut m);
    if let Some(dc) = dc {
        br.SetColor(&c);
        dc.DrawTextLayout(pt(x, y), &lay, br, D2D1_DRAW_TEXT_OPTIONS_NONE);
    }
    m.height
}
unsafe fn grad(dc: &ID2D1DeviceContext, a: Ponto, b: Ponto, st: &[(f32, Cor)]) -> Option<ID2D1LinearGradientBrush> {
    let rt: ID2D1RenderTarget = dc.cast().ok()?;
    let stops: Vec<D2D1_GRADIENT_STOP> = st.iter().map(|(p, c)| D2D1_GRADIENT_STOP { position: *p, color: *c }).collect();
    let gs = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP).ok()?;
    rt.CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: a, endPoint: b }, None, &gs).ok()
}
/// o ícone do item: squircle colorido (degradê de cima para baixo) com o símbolo branco
unsafe fn icone(dc: &ID2D1DeviceContext, br: &ID2D1SolidColorBrush, it: &Item, r: RectF) {
    let rt: ID2D1RenderTarget = dc.cast().unwrap();
    let rad = (r.right - r.left) * 0.225;
    let geo = squircle::squircle(ui::d2d(), r, rad);
    // sombra curta embaixo
    br.SetColor(&col(0.0, 0.0, 0.0, 0.16));
    if let Some(g) = squircle::squircle(ui::d2d(), rf(r.left + 1.0, r.top + 2.5, r.right - 1.0, r.bottom + 2.5), rad) {
        dc.FillGeometry(&g, br, None);
    }
    let Some(geo) = geo else { return };
    if let Some(lb) = grad(dc, pt(0.0, r.top), pt(0.0, r.bottom), &[(0.0, hexc(it.cor.0, 1.0)), (1.0, hexc(it.cor.1, 1.0))]) {
        dc.FillGeometry(&geo, &lb, None);
    }
    // brilho de vidro no alto (Tahoe e Golden Gate)
    if liquid::on() {
        if let Some(lb) = grad(dc, pt(0.0, r.top), pt(0.0, r.top + (r.bottom - r.top) * 0.55), &[(0.0, col(1.0, 1.0, 1.0, 0.28)), (1.0, col(1.0, 1.0, 1.0, 0.0))]) {
            dc.FillGeometry(&geo, &lb, None);
        }
        br.SetColor(&col(1.0, 1.0, 1.0, 0.30));
        dc.DrawGeometry(&geo, br, 1.0, None);
    }
    let (cx, cy, k) = ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0, r.right - r.left);
    if it.sym.is_empty() {
        // o notch da Ilha: cápsula preta com a "câmera" e uma onda de som verde
        let (pw, ph) = (k * 0.62, k * 0.24);
        let pr = rf(cx - pw / 2.0, cy - ph / 2.0, cx + pw / 2.0, cy + ph / 2.0);
        br.SetColor(&col(0.0, 0.0, 0.0, 1.0));
        dc.FillRoundedRectangle(&comum::rr(pr, ph / 2.0, ph / 2.0), br);
        br.SetColor(&col(1.0, 1.0, 1.0, 0.22));
        dc.DrawRoundedRectangle(&comum::rr(pr, ph / 2.0, ph / 2.0), br, 0.8, None);
        br.SetColor(&col(0.20, 0.22, 0.30, 1.0));
        dc.FillEllipse(&ell(pt(pr.right - ph * 0.55, cy), ph * 0.18, ph * 0.18), br);
        br.SetColor(&col(0.20, 0.85, 0.35, 1.0));
        for (i, hgt) in [0.30f32, 0.62, 0.42, 0.75, 0.36].iter().enumerate() {
            let x = pr.left + ph * 0.6 + i as f32 * ph * 0.26;
            let hh = ph * hgt * 0.8;
            dc.FillRoundedRectangle(&comum::rr(rf(x, cy - hh / 2.0, x + ph * 0.13, cy + hh / 2.0), ph * 0.06, ph * 0.06), br);
        }
        return;
    }
    let m = k * 0.24;
    br.SetColor(&col(1.0, 1.0, 1.0, 1.0));
    simbolo::draw(&rt, it.sym, rf(r.left + m, r.top + m, r.right - m, r.bottom - m), &br.cast().unwrap());
}
/// uma página inteira deslocada `ox` na horizontal
unsafe fn pagina(dc: &ID2D1DeviceContext, br: &ID2D1SolidColorBrush, idx: usize, ox: f32, dark: bool) {
    let it = &ITENS[idx];
    let text1 = if leo() { col(0.0, 0.0, 0.0, 0.88) } else if dark { col(1.0, 1.0, 1.0, 0.94) } else { col(0.0, 0.0, 0.0, 0.88) };
    let text2 = if dark && !leo() { col(1.0, 1.0, 1.0, 0.62) } else { col(0.0, 0.0, 0.0, 0.58) };
    let isz = 76.0;
    let c = DWRITE_TEXT_ALIGNMENT_CENTER;
    // mede antes para centralizar a página na altura (as curtas não ficam com um vazio embaixo)
    let ch = paragrafo(None, br, &tr(it.como), 13.0, DWRITE_FONT_WEIGHT_NORMAL, c, 0.0, 0.0, W - 88.0, text2);
    let (cl, cr) = (ox + 32.0, ox + W - 32.0);
    let tx = cl + 34.0;
    let tw_ = cr - 14.0 - tx;
    let hs: Vec<f32> = it.extra.iter().map(|e| paragrafo(None, br, &tr(e), 12.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, 0.0, 0.0, tw_, text1)).collect();
    let mut alt = 16.0;
    for h in &hs {
        alt += h + 8.0;
    }
    let total = isz + 14.0 + 36.0 + ch + if hs.is_empty() { 0.0 } else { 16.0 + alt };
    let itop = (44.0 + (322.0 - total) / 2.0).clamp(44.0, 56.0 + 40.0);
    icone(dc, br, it, rf(ox + (W - isz) / 2.0, itop, ox + (W + isz) / 2.0, itop + isz));
    let ty = itop + isz + 14.0;
    text(dc, br, &tr(it.titulo), 22.0, DWRITE_FONT_WEIGHT_BOLD, c, rf(ox + 20.0, ty, ox + W - 20.0, ty + 30.0), text1, true);
    let cy = ty + 36.0;
    paragrafo(Some(dc), br, &tr(it.como), 13.0, DWRITE_FONT_WEIGHT_NORMAL, c, ox + 44.0, cy, W - 88.0, text2);
    if it.extra.is_empty() {
        return;
    }
    // os detalhes num cartão cinza, cada um com um visto na cor de destaque
    let top = cy + ch + 16.0;
    let card = rf(cl, top, cr, top + alt);
    let cr_ = if liquid::on() { 14.0 } else { 9.0 };
    br.SetColor(&if leo() { col(1.0, 1.0, 1.0, 0.55) } else if dark { col(1.0, 1.0, 1.0, 0.07) } else { col(0.0, 0.0, 0.0, 0.045) });
    dc.FillRoundedRectangle(&comum::rr(card, cr_, cr_), br);
    br.SetColor(&if dark && !leo() { col(1.0, 1.0, 1.0, 0.08) } else { col(0.0, 0.0, 0.0, 0.07) });
    dc.DrawRoundedRectangle(&comum::rr(rf(card.left + 0.5, card.top + 0.5, card.right - 0.5, card.bottom - 0.5), cr_ - 0.5, cr_ - 0.5), br, 1.0, None);
    let rt: ID2D1RenderTarget = dc.cast().unwrap();
    let acc = if leo() { col(0.16, 0.45, 0.90, 1.0) } else { ui::accent() };
    let mut y = top + 12.0;
    for (e, h) in it.extra.iter().zip(hs.iter()) {
        // bolinha com o visto
        let bc = pt(cl + 19.0, y + 8.5);
        br.SetColor(&acc);
        dc.FillEllipse(&ell(bc, 7.5, 7.5), br);
        br.SetColor(&col(1.0, 1.0, 1.0, 1.0));
        if !simbolo::draw(&rt, "checkmark", rf(bc.x - 4.2, bc.y - 4.2, bc.x + 4.2, bc.y + 4.2), &br.cast().unwrap()) {
            draw_polyline(dc, br, &[pt(bc.x - 3.2, bc.y + 0.2), pt(bc.x - 0.8, bc.y + 2.6), pt(bc.x + 3.4, bc.y - 2.4)], 1.6, false, None);
        }
        paragrafo(Some(dc), br, &tr(e), 12.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, tx, y, tw_, text1);
        y += h + 8.0;
    }
}
unsafe fn com_opacidade(dc: &ID2D1DeviceContext, a: f32, f: impl FnOnce()) {
    if a >= 0.999 {
        f();
        return;
    }
    if a <= 0.001 {
        return;
    }
    let lp = D2D1_LAYER_PARAMETERS1 {
        contentBounds: rf(-1e6, -1e6, 1e6, 1e6),
        geometricMask: std::mem::ManuallyDrop::new(None),
        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        maskTransform: mat::ident(),
        opacity: a,
        opacityBrush: std::mem::ManuallyDrop::new(None),
        layerOptions: D2D1_LAYER_OPTIONS1_NONE,
    };
    dc.PushLayer(&lp, None);
    f();
    dc.PopLayer();
}
/// andamento da troca de página (0..1); 1 = parada
fn troca_u() -> f32 {
    let st = s();
    if st.foto.is_some() || anim::reduce_motion() {
        return 1.0;
    }
    let u = ((anim::now() - st.troca_at) / TROCA_MS).clamp(0.0, 1.0) as f32;
    anim::ease_out(u)
}
unsafe fn paint_on(dc: &ID2D1DeviceContext) {
    let st = s();
    let Ok(br) = dc.CreateSolidColorBrush(&col(0.0, 0.0, 0.0, 1.0), None) else { return };
    let r = radius();
    let dark = ui::dark() && !leo();
    let tint = if leo() {
        col(232.0 / 255.0, 232.0 / 255.0, 232.0 / 255.0, 1.0)
    } else if dark {
        col(0.12, 0.12, 0.13, 0.74)
    } else {
        col(0.96, 0.96, 0.97, 0.62)
    };
    if st.foto.is_some() {
        backdrop::foto_vidro(dc, rf(0.0, 0.0, W, H), r, tint);
    }
    if leo() {
        if let Some(lb) = grad(dc, pt(0.0, 0.0), pt(0.0, H), &[(0.0, col(0.93, 0.93, 0.93, 1.0)), (1.0, col(0.86, 0.86, 0.86, 1.0))]) {
            dc.FillRoundedRectangle(&comum::rr(rf(0.0, 0.0, W, H), r, r), &lb);
        }
    } else if !st.glass && st.foto.is_none() {
        br.SetColor(&if dark { col(0.145, 0.145, 0.15, 1.0) } else { col(0.95, 0.95, 0.96, 1.0) });
        dc.FillRoundedRectangle(&comum::rr(rf(0.0, 0.0, W, H), r, r), &br);
    }
    // borda: o fio claro do vidro no Tahoe/Golden Gate, o contorno comum nos outros
    if liquid::on() {
        if let Some(lb) = grad(dc, pt(0.0, 0.0), pt(0.0, H), &[(0.0, col(1.0, 1.0, 1.0, if dark { 0.30 } else { 0.85 })), (0.5, col(1.0, 1.0, 1.0, if dark { 0.10 } else { 0.35 })), (1.0, col(1.0, 1.0, 1.0, if dark { 0.18 } else { 0.6 }))]) {
            dc.DrawRoundedRectangle(&comum::rr(rf(0.75, 0.75, W - 0.75, H - 0.75), r - 0.75, r - 0.75), &lb, 1.5, None);
        }
    }
    br.SetColor(&if dark { col(1.0, 1.0, 1.0, 0.14) } else { col(0.0, 0.0, 0.0, if leo() { 0.40 } else { 0.12 }) });
    dc.DrawRoundedRectangle(&comum::rr(rf(0.5, 0.5, W - 0.5, H - 0.5), r - 0.5, r - 0.5), &br, 1.0, None);
    // só o fechar
    let c0 = pt(light_x0(), light_y());
    let on = st.active || st.hover == 0;
    br.SetColor(&if on { semaforo::close() } else if dark { col(1.0, 1.0, 1.0, 0.16) } else { col(0.0, 0.0, 0.0, 0.14) });
    dc.FillEllipse(&ell(c0, LIGHT_R, LIGHT_R), &br);
    if leo() {
        semaforo::gloss(&dc.cast().unwrap(), c0, LIGHT_R, &br);
    }
    if st.hover == 0 {
        br.SetColor(&col(0.30, 0.0, 0.0, 0.75));
        draw_strokes(dc, &br, &[(pt(c0.x - 2.6, c0.y - 2.6), pt(c0.x + 2.6, c0.y + 2.6)), (pt(c0.x - 2.6, c0.y + 2.6), pt(c0.x + 2.6, c0.y - 2.6))], 1.2, None);
    }
    let text1 = if dark { col(1.0, 1.0, 1.0, 0.94) } else { col(0.0, 0.0, 0.0, 0.88) };
    let text2 = if dark { col(1.0, 1.0, 1.0, 0.55) } else { col(0.0, 0.0, 0.0, 0.50) };
    // cabeçalho: "Novidades do WacOS" e a versão
    text(dc, &br, &tr("Novidades do WacOS"), 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER, rf(60.0, light_y() - 10.0, W - 60.0, light_y() + 10.0), text1, false);
    let tag = versao();
    if !tag.is_empty() {
        text(dc, &br, &tag, 11.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_TRAILING, rf(W - 120.0, light_y() - 9.0, W - 18.0, light_y() + 9.0), text2, false);
    }
    // as páginas: a nova entra deslizando do lado do movimento, a antiga sai cruzando
    let u = troca_u();
    let clip = rf(1.0, 38.0, W - 1.0, 372.0);
    dc.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    if u < 1.0 && st.from != st.page {
        let dir = if st.page > st.from { 1.0 } else { -1.0 };
        let d = 46.0;
        let from = st.from;
        com_opacidade(dc, 1.0 - u, || pagina(dc, &br, from, -dir * d * u, dark));
        let page = st.page;
        com_opacidade(dc, u, || pagina(dc, &br, page, dir * d * (1.0 - u), dark));
    } else {
        pagina(dc, &br, st.page, 0.0, dark);
    }
    dc.PopAxisAlignedClip();
    // bolinhas das páginas (clicáveis)
    st.dots.clear();
    let (dp, dy) = (16.0, 380.0);
    let x0 = W / 2.0 - dp * (N as f32 - 1.0) / 2.0;
    for i in 0..N {
        let cc = pt(x0 + i as f32 * dp, dy);
        st.dots.push(rf(cc.x - dp / 2.0, dy - 8.0, cc.x + dp / 2.0, dy + 8.0));
        let ativo = i == st.page;
        br.SetColor(&if ativo { text1 } else if st.hover == 10 + i as i32 { text2 } else if dark { col(1.0, 1.0, 1.0, 0.25) } else { col(0.0, 0.0, 0.0, 0.20) });
        dc.FillEllipse(&ell(cc, 3.5, 3.5), &br);
    }
    // botões: "Não mostrar de novo" (cinza) à esquerda e "Continuar" (destaque) à direita
    let (bh, by) = (if gg() { 30.0 } else { 28.0 }, H - 22.0 - if gg() { 30.0 } else { 28.0 });
    let rad = btn_r(bh);
    let nao = tr("Não mostrar de novo");
    let cont = tr("Continuar");
    let bw = |t: &str| (ui::text_width(&ui::fmt(13.0, DWRITE_FONT_WEIGHT_NORMAL), t) + 34.0).ceil().max(96.0);
    let wn = bw(&nao);
    let wc = bw(&cont).max(110.0);
    st.btn_nao = rf(20.0, by, 20.0 + wn, by + bh);
    st.btn_cont = rf(W - 20.0 - wc, by, W - 20.0, by + bh);
    let c = DWRITE_TEXT_ALIGNMENT_CENTER;
    let down_n = st.press == 1 && st.hover == 1;
    br.SetColor(&if dark { col(1.0, 1.0, 1.0, if down_n { 0.30 } else if st.hover == 1 { 0.22 } else { 0.15 }) } else { col(0.0, 0.0, 0.0, if down_n { 0.16 } else if st.hover == 1 { 0.11 } else { 0.07 }) });
    dc.FillRoundedRectangle(&comum::rr(st.btn_nao, rad, rad), &br);
    text(dc, &br, &nao, 13.0, DWRITE_FONT_WEIGHT_NORMAL, c, st.btn_nao, text1, false);
    let down_c = st.press == 2 && st.hover == 2;
    let acc = if leo() { col(0.20, 0.50, 0.95, 1.0) } else { ui::accent() };
    if let Some(lb) = grad(dc, pt(0.0, by), pt(0.0, by + bh), &[(0.0, col((acc.r + 0.10).min(1.0), (acc.g + 0.10).min(1.0), (acc.b + 0.08).min(1.0), 1.0)), (1.0, acc)]) {
        dc.FillRoundedRectangle(&comum::rr(st.btn_cont, rad, rad), &lb);
    }
    if down_c {
        br.SetColor(&col(0.0, 0.0, 0.0, 0.18));
        dc.FillRoundedRectangle(&comum::rr(st.btn_cont, rad, rad), &br);
    } else if st.hover == 2 {
        br.SetColor(&col(1.0, 1.0, 1.0, 0.10));
        dc.FillRoundedRectangle(&comum::rr(st.btn_cont, rad, rad), &br);
    }
    text(dc, &br, &cont, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, c, st.btn_cont, col(1.0, 1.0, 1.0, 1.0), false);
}
fn paint() {
    let st = s();
    if st.foto.is_none() && (st.wnd.0.is_null() || !unsafe { IsWindowVisible(st.wnd).as_bool() }) {
        return;
    }
    let k = sc();
    let (wpx, hpx) = ((W * k).round() as i32, (H * k).round() as i32);
    if let Some(fp) = st.foto {
        st.s.foto_pos = fp;
    }
    let Some(dc) = ui::gpu_begin(&mut st.s, wpx, hpx, k) else { return };
    unsafe { paint_on(&dc) };
    ui::gpu_end(&mut st.s);
    if st.foto.is_some() {
        return;
    }
    if st.glass {
        let dark = ui::dark() && !leo();
        let tint = if leo() {
            col(232.0 / 255.0, 232.0 / 255.0, 232.0 / 255.0, 1.0)
        } else if dark {
            col(0.12, 0.12, 0.13, 0.74)
        } else {
            col(0.96, 0.96, 0.97, 0.62)
        };
        backdrop::set_pieces(st.back, wpx as f32, hpx as f32, &[backdrop::Piece { r: rf(0.0, 0.0, wpx as f32, hpx as f32), radius: radius() * k, ..Default::default() }], tint, if leo() { 0.0 } else { 30.0 });
    }
    // entrada: a mola comum dos painéis, em volta do centro
    let mo = anim::panel_in(anim::now() - st.open_at);
    ui::gpu_motion(&st.s, mo.scale, wpx as f32 / 2.0, hpx as f32 / 2.0, mo.fade);
    if st.glass {
        backdrop::fade(st.back, mo.fade, mo.scale, wpx as f32 / 2.0, hpx as f32 / 2.0);
    }
}
fn animando() -> bool {
    let st = s();
    !anim::panel_in(anim::now() - st.open_at).done || (anim::now() - st.troca_at) < TROCA_MS + 20.0
}
fn close(motivo: &str) {
    let st = s();
    if unsafe { IsWindowVisible(st.wnd).as_bool() } {
        crate::log!("novidades: fechada ({motivo}) na página {}", st.page + 1);
    }
    st.fechando = true;
    unsafe {
        let _ = KillTimer(st.wnd, TIMER_AUTO);
        let _ = ShowWindow(st.wnd, SW_HIDE);
        let _ = ShowWindow(st.back, SW_HIDE);
    }
    st.fechando = false;
    ui::frame_clock(st.wnd, WM_NV_FRAME, false);
    st.hover = -1;
    st.press = -1;
    marca_vista();
}
fn vai(p: usize) {
    let st = s();
    let p = p.min(N - 1);
    if p == st.page {
        return;
    }
    st.from = st.page;
    st.page = p;
    st.troca_at = anim::now();
    paint();
    ui::frame_clock(st.wnd, WM_NV_FRAME, true);
}
fn hit(p: Ponto) -> i32 {
    let st = s();
    let (dx, dy) = (p.x - light_x0(), p.y - light_y());
    if dx * dx + dy * dy <= (LIGHT_R + 2.0).powi(2) {
        return 0;
    }
    let inside = |r: &RectF| p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom;
    if inside(&st.btn_nao) {
        return 1;
    }
    if inside(&st.btn_cont) {
        return 2;
    }
    if let Some(i) = st.dots.iter().position(inside) {
        return 10 + i as i32;
    }
    -1
}
fn click(what: i32) {
    match what {
        0 => close("botão fechar"),
        1 => {
            // "Não mostrar de novo": as próximas versões não abrem a janela sozinhas (o menu da maçã ainda abre)
            shell::set_setting("novidades", "0");
            close("não mostrar de novo");
        }
        2 => {
            if s().page + 1 >= N {
                close("continuar na última página");
            } else {
                vai(s().page + 1);
            }
        }
        10.. => vai((what - 10) as usize),
        _ => {}
    }
}
unsafe extern "system" fn proc_(h: HWND, m: u32, w_: WPARAM, l: LPARAM) -> LRESULT {
    let st = s();
    match m {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(h, &mut ps);
            let _ = EndPaint(h, &ps);
            paint();
            LRESULT(0)
        }
        WM_NV_FRAME => {
            ui::frame_ack(h, WM_NV_FRAME);
            paint();
            if !animando() {
                ui::frame_clock(h, WM_NV_FRAME, false);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if w_.0 == TIMER_AUTO {
                let _ = KillTimer(h, TIMER_AUTO);
                // não atropela a tela de bloqueio nem um jogo em tela cheia: tenta de novo depois
                if crate::bloqueio::active() || crate::jogo::ativo() {
                    SetTimer(h, TIMER_AUTO, 5000, None);
                } else {
                    crate::log!("novidades: abrindo depois da atualização");
                    show_page(0);
                }
            }
            LRESULT(0)
        }
        WM_SHOWWINDOW if w_.0 == 0 && !st.fechando => {
            crate::log!("novidades: escondida por fora (WM_SHOWWINDOW, motivo {})", l.0);
            DefWindowProcW(h, m, w_, l)
        }
        WM_WINDOWPOSCHANGING if !st.fechando => {
            let wp = &*(l.0 as *const WINDOWPOS);
            if wp.flags.0 & SWP_HIDEWINDOW.0 != 0 {
                crate::log!("novidades: escondida por fora (SetWindowPos)");
            }
            DefWindowProcW(h, m, w_, l)
        }
        WM_ACTIVATE => {
            st.active = w_.0 & 0xFFFF != WA_INACTIVE as usize;
            paint();
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let k = w_.0 as u16;
            if k == VK_ESCAPE.0 || (k == b'W' as u16 && GetKeyState(VK_CONTROL.0 as i32) < 0) {
                close("tecla");
            } else if k == VK_RIGHT.0 || k == VK_NEXT.0 {
                vai(st.page + 1);
            } else if k == VK_LEFT.0 || k == VK_PRIOR.0 {
                vai(st.page.saturating_sub(1));
            } else if k == VK_RETURN.0 || k == VK_SPACE.0 {
                click(2);
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            // a roda (ou o deslizar do touchpad) também passa as páginas
            let d = ((w_.0 >> 16) & 0xFFFF) as u16 as i16;
            let frente = if m == WM_MOUSEHWHEEL { d > 0 } else { d < 0 };
            if anim::now() - st.troca_at > TROCA_MS * 0.8 {
                if frente {
                    vai(st.page + 1);
                } else {
                    vai(st.page.saturating_sub(1));
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
            let k = sc();
            let p = pt(get_x_lparam(l) as f32 / k, get_y_lparam(l) as f32 / k);
            let ht = hit(p);
            if m == WM_LBUTTONDOWN {
                if ht < 0 {
                    // arrasta por qualquer lugar
                    let _ = ReleaseCapture();
                    SendMessageW(h, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
                    return LRESULT(0);
                }
                st.press = ht;
                SetCapture(h);
            } else if m == WM_LBUTTONUP {
                let was = st.press;
                st.press = -1;
                let _ = ReleaseCapture();
                if was >= 0 && was == ht {
                    click(ht);
                    if ht <= 1 {
                        return LRESULT(0);
                    }
                }
            } else {
                let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
            }
            if ht != st.hover || m != WM_MOUSEMOVE {
                st.hover = ht;
                paint();
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if st.hover >= 0 && st.press < 0 {
                st.hover = -1;
                paint();
            }
            LRESULT(0)
        }
        WM_MOVE => {
            if IsWindowVisible(st.back).as_bool() {
                let mut r = RECT::default();
                let _ = GetWindowRect(h, &mut r);
                let _ = SetWindowPos(st.back, None, r.left, r.top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            close("WM_CLOSE");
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
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(back_proc), hInstance: hi, lpszClassName: w!("ShellNovidadesFundo"), ..Default::default() });
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc_), hInstance: hi, lpszClassName: w!("ShellNovidades"), hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), ..Default::default() });
        // o fundo de vidro é o dono da janela de cima (como no Sobre Este Mac)
        st.back = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP, w!("ShellNovidadesFundo"), w!(""), WS_POPUP, 0, 0, 10, 10, None, None, hi, None).unwrap_or_default();
        if st.back.0.is_null() {
            return false;
        }
        st.glass = backdrop::attach(st.back);
        let corner: u32 = if st.glass { 1 } else { 2 };
        if !st.glass {
            let _ = DestroyWindow(st.back);
            st.back = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("ShellNovidadesFundo"), w!(""), WS_POPUP, 0, 0, 10, 10, None, None, hi, None).unwrap_or_default();
            ui::acrylic(st.back, if ui::dark() { 0xE020_1E1E } else { 0xE0F6_F6F6 });
        }
        let _ = DwmSetWindowAttribute(st.back, DWMWINDOWATTRIBUTE(33), &corner as *const _ as *const _, 4);
        let none: u32 = 0xFFFF_FFFE;
        let _ = DwmSetWindowAttribute(st.back, DWMWINDOWATTRIBUTE(34), &none as *const _ as *const _, 4);
        st.wnd = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP, w!("ShellNovidades"), w!("Novidades do WacOS"), WS_POPUP, 0, 0, 10, 10, st.back, None, hi, None).unwrap_or_default();
        if st.wnd.0.is_null() {
            return false;
        }
    }
    apps::ours().push(st.wnd);
    apps::ours().push(st.back);
    st.s.hwnd = st.wnd;
    true
}
/// menu da maçã e Ajustes > Geral: abre na primeira página
pub fn show() {
    show_page(0);
}
fn show_page(p: usize) {
    let st = s();
    if st.wnd.0.is_null() {
        return;
    }
    st.page = p.min(N - 1);
    st.from = st.page;
    st.troca_at = -1e9;
    unsafe {
        if !IsWindowVisible(st.wnd).as_bool() {
            let k = sc();
            let (wpx, hpx) = ((W * k).round() as i32, (H * k).round() as i32);
            let mut c = POINT::default();
            let _ = GetCursorPos(&mut c);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromPoint(c, MONITOR_DEFAULTTOPRIMARY), &mut mi);
            let (x, y) = ((mi.rcWork.left + mi.rcWork.right - wpx) / 2, mi.rcWork.top + (mi.rcWork.bottom - mi.rcWork.top - hpx) / 3);
            let _ = SetWindowPos(st.back, HWND_TOP, x, y, wpx, hpx, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            let _ = SetWindowPos(st.wnd, HWND_TOP, x, y, wpx, hpx, SWP_NOACTIVATE);
            st.open_at = anim::now();
            let _ = ShowWindow(st.wnd, SW_SHOW);
            paint();
            ui::frame_clock(st.wnd, WM_NV_FRAME, true);
        }
        st.hover = -1;
        st.press = -1;
        let fg = GetForegroundWindow();
        let ft = if fg.0.is_null() { 0 } else { GetWindowThreadProcessId(fg, None) };
        let me = comum::windows::Win32::System::Threading::GetCurrentThreadId();
        let att = ft != 0 && ft != me && comum::windows::Win32::System::Threading::AttachThreadInput(me, ft, true).as_bool();
        let _ = SetWindowPos(st.back, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        let _ = SetForegroundWindow(st.wnd);
        let _ = SetFocus(st.wnd);
        if att {
            let _ = comum::windows::Win32::System::Threading::AttachThreadInput(me, ft, false);
        }
    }
    st.active = true;
    paint();
    // aberta: já conta como vista (se o Shell cair antes de fechar, não volta a abrir sozinha)
    marca_vista();
}
/// modo foto: a janela no lugar dela, na página `pag`
pub fn foto(tela_w: f32, tela_h: f32, pag: usize) {
    let st = s();
    st.active = true;
    st.page = pag.min(N - 1);
    st.from = st.page;
    let k = ui::foto_scale();
    let top = crate::menubar::bar_pt();
    st.foto = Some(((tela_w - W) / 2.0 * k, (top + (tela_h - top - H) / 3.0) * k));
    paint();
}
