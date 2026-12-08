use super::*;
use comum::windows::Win32::Graphics::DirectWrite::*;

fn symbol(code: char, r: RectF, color: Cor) {
    let font = ui::icon_family();
    let format = ui::fmt_full(
        16.0,
        DWRITE_FONT_WEIGHT_NORMAL,
        DWRITE_TEXT_ALIGNMENT_CENTER,
        false,
        Some(&font),
    );
    ui::text(&code.to_string(), &format, r, color);
}

fn action_icon(code: char, r: RectF, action: Action, enabled: bool) {
    if enabled && s().hot == Some(s().hits.len()) {
        ui::fill(r, Cor { a: 0.08, ..ink() }, 7.0);
    }
    let color = if enabled {
        ink()
    } else {
        Cor { a: 0.25, ..ink() }
    };
    if action == Action::Extract(true) {
        let x = (r.left + r.right) / 2.0;
        let y = (r.top + r.bottom) / 2.0;
        // Open selection box and an arrow into it.
        comum::app2d::polyline(
            &[comum::pt(x - 6.0, y - 2.0), comum::pt(x - 6.0, y + 5.5), comum::pt(x + 6.0, y + 5.5), comum::pt(x + 6.0, y - 2.0)],
            color,
            1.15,
            false,
        );
        comum::app2d::strokes(
            &[
                (comum::pt(x, y - 7.0), comum::pt(x, y + 1.8)),
                (comum::pt(x - 2.5, y - 0.5), comum::pt(x, y + 1.8)),
                (comum::pt(x + 2.5, y - 0.5), comum::pt(x, y + 1.8)),
            ],
            color,
            1.15,
        );
    } else {
        symbol(code, r, color);
    }
    if enabled {
        s().hits.push((r, action));
    }
}

pub(super) fn search_rect(w: f32) -> RectF {
    rf(w - 177.0, 12.0, w - 14.0, 38.0)
}

pub(super) fn toolbar(w: f32, busy: bool) {
    let (dark, golden, liquid, leopard) = s().appearance;
    let h = chrome::HEIGHT;
    let band = rf(0.0, 0.0, w, h);
    if leopard {
        unsafe {
            comum::leopard::metal(ui::rt(), band, s().active, dark, true, 0.0);
        }
    } else {
        ui::fill(band, ui::sidebar_color(), 0.0);
        if liquid {
            let wash = if dark {
                col(1.0, 1.0, 1.0, if golden { 0.035 } else { 0.045 })
            } else {
                col(1.0, 1.0, 1.0, 0.34)
            };
            ui::fill(band, wash, 0.0);
        }
    }
    ui::line(
        comum::pt(0.0, h - 0.5),
        comum::pt(w, h - 0.5),
        divider(),
        1.0,
    );
    chrome::lights();

    let browser = s().view == View::Browser;
    let back = !browser || !s().folders.is_empty();
    let left = if back {
        action_icon('\u{e76b}', rf(77.0, 10.0, 106.0, 40.0), Action::Back, !busy);
        114.0
    } else {
        84.0
    };
    let title = match s().view {
        View::Browser => s()
            .path
            .as_deref()
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| tr(TITLE)),
        View::Create => tr("Novo arquivo"),
        View::Preferences => tr("Preferências"),
    };
    let end = if browser { w - 490.0 } else { w - 20.0 };
    ui::text(
        &title,
        &ui::fmt_w(14.5, DWRITE_FONT_WEIGHT_SEMI_BOLD),
        rf(left, 0.0, end, h),
        ink(),
    );

    if !browser {
        return;
    }
    let tools = [
        ('\u{e838}', Action::Open, true),
        ('\u{e896}', Action::Extract(false), !s().entries.is_empty()),
        ('\u{e8ee}', Action::Extract(true), !s().selected.is_empty()),
        ('\u{e710}', Action::New, true),
        ('\u{e8f4}', Action::AddMenu, s().archive_ready),
        ('\u{e890}', Action::TogglePane, true),
        ('\u{e8d7}', Action::Password, encrypted()),
        ('\u{e713}', Action::Preferences, true),
    ];
    for (i, (icon, action, enabled)) in tools.into_iter().enumerate() {
        let x = w - 478.0 + i as f32 * 36.0;
        action_icon(icon, rf(x, 9.0, x + 32.0, 41.0), action, enabled && !busy);
    }

    let r = search_rect(w);
    if liquid {
        ui::glass_field(r, dark);
    } else {
        ui::fill(r, Cor { a: 0.055, ..ink() }, 7.0);
        ui::stroke_rect(r, divider(), 7.0, 0.75);
    }
    ui::icon_search(comum::pt(r.left + 13.0, 24.0), subtle(), 0.64);
    let search = if s().search.is_empty() {
        tr("Buscar…")
    } else {
        s().search.clone()
    };
    label(
        &search,
        rf(r.left + 24.0, r.top, r.right - 5.0, r.bottom),
        subtle(),
    );
    if !busy {
        s().hits.push((r, Action::Search));
    }
}

pub(super) fn hint(action: Action) -> Option<String> {
    Some(tr(match action {
        Action::Open => "Abrir…",
        Action::Extract(false) => "Expandir tudo",
        Action::Extract(true) => "Expandir seleção",
        Action::New => "Novo arquivo…",
        Action::AddMenu => "Adicionar ao arquivo",
        Action::TogglePane => "Painel de visualização",
        Action::Password => "Senha…",
        Action::Preferences => "Preferências",
        Action::Back => "Voltar",
        _ => return None,
    }))
}

pub(super) fn breadcrumb(w: f32) {
    if s().path.is_none() {
        return;
    }
    let r = rf(0.0, chrome::HEIGHT, w, super::table_top());
    ui::fill(r, Cor { a: 0.026, ..ink() }, 0.0);
    let name = s()
        .path
        .as_deref()
        .and_then(Path::file_name)
        .unwrap_or_default()
        .to_string_lossy();
    let path = s().folders.trim_end_matches('/').replace('/', "  ›  ");
    label(
        &if path.is_empty() {
            format!("{name}  /")
        } else {
            format!("{name}  ›  {path}")
        },
        rf(20.0, r.top, w - 20.0, r.bottom),
        subtle(),
    );
    ui::line(
        comum::pt(0.0, r.bottom - 0.5),
        comum::pt(w, r.bottom - 0.5),
        divider(),
        0.65,
    );
}

fn card(title: &str, x: f32, y: f32, width: f32, count: f32) {
    ui::text(
        &tr(title),
        &ui::fmt_w(13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD),
        rf(x + 4.0, y - 27.0, x + width, y - 2.0),
        ink(),
    );
    let dark = s().appearance.0;
    let radius = if s().appearance.2 { 15.0 } else { 10.0 };
    let r = rf(x, y, x + width, y + count * 43.0);
    ui::fill(
        r,
        if dark {
            rgb(42, 42, 46, 1.0)
        } else {
            rgb(255, 255, 255, 1.0)
        },
        radius,
    );
    ui::stroke_rect(r, Cor { a: 0.09, ..ink() }, radius, 1.0);
    for row in 1..count as i32 {
        let y = y + row as f32 * 43.0;
        ui::line(
            comum::pt(x + 14.0, y),
            comum::pt(x + width - 14.0, y),
            divider(),
            0.65,
        );
    }
}

fn dropdown(title: &str, value: &str, action: Action, x: f32, y: f32, w: f32) {
    dropdown_enabled(title, value, action, x, y, w, true);
}
fn dropdown_enabled(
    title: &str,
    value: &str,
    action: Action,
    x: f32,
    y: f32,
    w: f32,
    enabled: bool,
) {
    label(&tr(title), rf(x + 15.0, y, x + w - 225.0, y + 43.0), ink());
    let r = rf(x + w - 224.0, y + 9.0, x + w - 13.0, y + 34.0);
    let hot = s().hot == Some(s().hits.len());
    ui::fill(
        r,
        Cor {
            a: if hot { 0.1 } else { 0.055 },
            ..ink()
        },
        6.0,
    );
    label(
        value,
        rf(r.left + 9.0, r.top, r.right - 24.0, r.bottom),
        ink(),
    );
    symbol(
        '\u{e70d}',
        rf(r.right - 24.0, r.top, r.right, r.bottom),
        subtle(),
    );
    if enabled {
        s().hits.push((r, action));
    }
}

pub(super) fn preferences(w: f32) {
    let width = (w - 72.0).min(646.0);
    let x = (w - width) / 2.0;
    let y = 93.0;
    let custom = s().prefs.location == 2;
    card("Extração", x, y, width, if custom { 4.0 } else { 3.0 });
    dropdown(
        "Local de extração",
        &tr(LOCATIONS[s().prefs.location]),
        Action::Location,
        x,
        y,
        width,
    );
    let mut next = y + 43.0;
    if custom {
        label(
            &tr("Destino"),
            rf(x + 15.0, next, x + 146.0, next + 43.0),
            ink(),
        );
        label(
            &s().prefs.custom,
            rf(x + 148.0, next, x + width - 136.0, next + 43.0),
            subtle(),
        );
        button(
            &tr("Escolher…"),
            rf(x + width - 126.0, next + 9.0, x + width - 13.0, next + 34.0),
            Action::Custom,
            true,
        );
        next += 43.0;
    }
    dropdown(
        "Após expandir",
        &tr(AFTER[s().prefs.after]),
        Action::After,
        x,
        next,
        width,
    );
    next += 43.0;
    label(
        &tr("Mostrar extração no Finder"),
        rf(x + 15.0, next, x + width - 68.0, next + 43.0),
        ink(),
    );
    let r = rf(x + width - 52.0, next + 12.0, x + width - 14.0, next + 31.0);
    let on = s().prefs.reveal;
    ui::fill(
        r,
        if on {
            accent(1.0)
        } else {
            Cor { a: 0.17, ..ink() }
        },
        9.5,
    );
    ui::circle(
        comum::pt(if on { r.right - 9.5 } else { r.left + 9.5 }, next + 21.5),
        7.4,
        col(1.0, 1.0, 1.0, 1.0),
        true,
        0.0,
    );
    s().hits.push((r, Action::Reveal));
    next += 86.0;
    card("Compressão", x, next, width, 2.0);
    dropdown(
        "Formato padrão",
        Format::ALL[s().prefs.format].extension(),
        Action::DefaultFormat,
        x,
        next,
        width,
    );
    dropdown(
        "Após comprimir",
        &tr(AFTER_CREATE[s().prefs.after_create]),
        Action::AfterCreate,
        x,
        next + 43.0,
        width,
    );
}

pub(super) fn popup(action: Action, values: &[String], current: usize) -> Option<usize> {
    use comum::ctxmenu::{self, Item};
    let anchor = s().hits.iter().find(|(_, a)| *a == action)?.0;
    let point = ui::to_screen(
        ui::wnd(),
        (anchor.left * ui::sc()) as i32,
        (anchor.bottom * ui::sc()) as i32,
    );
    let items = values
        .iter()
        .enumerate()
        .map(|(i, value)| Item::new(value.clone(), i as i32 + 1).checked(i == current))
        .collect::<Vec<_>>();
    let choice = ctxmenu::show_items(ui::wnd(), point, &items);
    (choice > 0)
        .then(|| (choice - 1) as usize)
        .filter(|i| *i < values.len())
}

pub(super) fn entry_icon(x: f32, y: f32, directory: bool, name: &str) {
    if directory {
        let leopard = s().appearance.3;
        let tab = if leopard {
            rgb(78, 135, 174, 1.0)
        } else {
            rgb(33, 147, 217, 1.0)
        };
        let face = if leopard {
            rgb(131, 179, 211, 1.0)
        } else {
            rgb(73, 186, 246, 1.0)
        };
        ui::fill(rf(x, y - 6.0, x + 8.0, y - 1.0), tab, 1.5);
        ui::fill(rf(x, y - 4.0, x + 16.0, y + 6.0), tab, 1.6);
        ui::fill(rf(x, y - 2.0, x + 16.0, y + 6.0), face, 1.5);
        ui::line(
            comum::pt(x + 1.5, y - 1.8),
            comum::pt(x + 14.5, y - 1.8),
            col(1.0, 1.0, 1.0, 0.42),
            0.7,
        );
    } else if !art::file(name, x, y) {
        let rect = rf(x + 2.0, y - 7.5, x + 14.0, y + 7.5);
        ui::fill(
            rect,
            if s().appearance.0 {
                rgb(222, 224, 230, 1.0)
            } else {
                rgb(255, 255, 255, 1.0)
            },
            1.8,
        );
        ui::stroke_rect(rect, rgb(131, 143, 158, 0.8), 1.8, 0.65);
        for offset in [-1.0, 2.0, 5.0] {
            ui::line(
                comum::pt(x + 4.0, y + offset),
                comum::pt(x + 12.0, y + offset),
                rgb(130, 151, 173, 0.9),
                0.65,
            );
        }
    }
}

pub(super) fn primary(title: &str, r: RectF, action: Action, enabled: bool) {
    use comum::windows::Win32::Graphics::DirectWrite::*;
    ui::fill(
        r,
        if enabled {
            accent(if s().hot == Some(s().hits.len()) {
                0.83
            } else {
                1.0
            })
        } else {
            Cor { a: 0.10, ..ink() }
        },
        7.0,
    );
    ui::text(
        &tr(title),
        &ui::fmt_wa(
            13.0,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        ),
        r,
        if enabled {
            col(1.0, 1.0, 1.0, 1.0)
        } else {
            subtle()
        },
    );
    if enabled {
        s().hits.push((r, action));
    }
}

fn form(w: f32) -> (f32, f32) {
    let width = (w - 72.0).min(646.0);
    ((w - width) * 0.5, width)
}

const ITEMS_TOP: f32 = 88.0;
fn settings_top() -> f32 {
    238.0
}

pub(super) fn create_password_rect(w: f32) -> RectF {
    let (x, width) = form(w);
    let y = settings_top() + 2.0 * 43.0;
    rf(x + width - 224.0, y + 9.0, x + width - 46.0, y + 34.0)
}

pub(super) fn create(w: f32, bottom: f32, busy: bool) {
    let (x, width) = form(w);
    card("Itens para comprimir", x, ITEMS_TOP, width, 2.4);
    let offset = s().scroll.min(s().inputs.len().saturating_sub(2));
    if s().inputs.is_empty() {
        label(
            &tr("Solte arquivos ou pastas aqui"),
            rf(
                x + 15.0,
                ITEMS_TOP + 4.0,
                x + width - 14.0,
                ITEMS_TOP + 64.0,
            ),
            subtle(),
        );
    }
    for i in offset..(offset + 2).min(s().inputs.len()) {
        let path = s().inputs[i].clone();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let y = ITEMS_TOP + 4.0 + (i - offset) as f32 * 29.0;
        let size = s().sizes.get(&path);
        let (directory, bytes) = match size {
            Some(Some((dir, bytes))) => (*dir, format_size(*bytes)),
            Some(None) => (false, "—".into()),
            None => (false, tr("Calculando…")),
        };
        entry_icon(x + 15.0, y + 14.5, directory, &name);
        label(&name, rf(x + 39.0, y, x + width - 157.0, y + 29.0), ink());
        label(
            &bytes,
            rf(x + width - 150.0, y, x + width - 39.0, y + 29.0),
            subtle(),
        );
        action_icon(
            '\u{e711}',
            rf(x + width - 38.0, y, x + width - 13.0, y + 29.0),
            Action::Remove(i),
            !busy,
        );
    }
    let button_y = ITEMS_TOP + 69.0;
    text_button(
        "Adicionar arquivos…",
        x + 14.0,
        button_y,
        157.0,
        Action::Add(false),
        !busy,
    );
    text_button(
        "Adicionar pastas…",
        x + 180.0,
        button_y,
        157.0,
        Action::Add(true),
        !busy,
    );
    if s().inputs.len() > 2 {
        label(
            &format!(
                "{}–{} / {}",
                offset + 1,
                (offset + 2).min(s().inputs.len()),
                s().inputs.len()
            ),
            rf(
                x + width - 115.0,
                button_y,
                x + width - 14.0,
                button_y + 29.0,
            ),
            subtle(),
        );
    }

    let y = settings_top();
    card("Ajustes do arquivo", x, y, width, 4.0);
    dropdown_enabled(
        "Formato",
        Format::ALL[s().format].extension(),
        Action::Format,
        x,
        y,
        width,
        !busy,
    );
    dropdown_enabled(
        "Nível de compressão",
        &tr(LEVELS[s().level]),
        Action::Level,
        x,
        y + 43.0,
        width,
        !busy && Format::ALL[s().format] != Format::Tar,
    );
    let r = create_password_rect(w);
    let enabled = !busy && Format::ALL[s().format].supports_password();
    label(
        &tr("Senha (AES-256)"),
        rf(x + 15.0, y + 86.0, r.left - 8.0, y + 129.0),
        ink(),
    );
    ui::fill(r, Cor { a: 0.055, ..ink() }, 6.0);
    let text = if s().create_visible {
        s().password.clone()
    } else {
        "•".repeat(s().password.chars().count().min(64))
    };
    label(
        &text,
        rf(r.left + 8.0, r.top, r.right - 6.0, r.bottom),
        ink(),
    );
    action_icon(
        if s().create_visible {
            '\u{ed1a}'
        } else {
            '\u{e890}'
        },
        rf(r.right + 4.0, r.top, r.right + 31.0, r.bottom),
        Action::CreateReveal,
        enabled,
    );
    if enabled {
        s().hits.push((r, Action::CreatePassword));
    }
    label(
        &tr("Destino"),
        rf(x + 15.0, y + 129.0, x + 146.0, y + 172.0),
        ink(),
    );
    let destination = s().output.clone().or_else(suggested_output);
    let available = width - 279.0;
    let path = destination
        .as_deref()
        .map(|path| compact_path(path, available))
        .unwrap_or_default();
    label(
        &path,
        rf(x + 146.0, y + 129.0, x + width - 129.0, y + 172.0),
        subtle(),
    );
    button(
        &tr("Escolher…"),
        rf(x + width - 120.0, y + 138.0, x + width - 13.0, y + 163.0),
        Action::Destination,
        !busy,
    );
    let y = (y + 185.0).min(bottom - 24.0);
    primary(
        "Comprimir",
        rf(x + width - 151.0, y, x + width, y + 30.0),
        Action::Create,
        !busy && !s().inputs.is_empty(),
    );
}

pub(super) fn format_size(bytes: u64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MiB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn compact_path(path: &Path, width: f32) -> String {
    let full = path.to_string_lossy();
    let font = ui::fmt(13.0);
    if ui::text_w(&font, &full) <= width {
        return full.into_owned();
    }
    let file = path.file_name().unwrap_or_default().to_string_lossy();
    let suffix = format!("…\\{file}");
    let mut prefix = String::new();
    if let Some(parent) = path.parent() {
        for c in parent.to_string_lossy().chars() {
            prefix.push(c);
            if ui::text_w(&font, &format!("{prefix}{suffix}")) > width {
                prefix.pop();
                break;
            }
        }
    }
    format!("{prefix}{suffix}")
}

pub(super) fn status_bar(w: f32, h: f32) {
    let (dark, _, _, leopard) = s().appearance;
    let r = rf(0.0, h - 26.0, w, h);
    if leopard {
        unsafe {
            comum::leopard::metal(ui::rt(), r, s().active, dark, false, 0.0);
        }
    } else {
        ui::fill(r, ui::sidebar_color(), 0.0);
    }
    ui::line(
        comum::pt(0.0, r.top + 0.5),
        comum::pt(w, r.top + 0.5),
        divider(),
        1.0,
    );
    let st = s();
    let totals = if st.archive_ready {
        let size = format_size(st.unpacked_size);
        let packed = st
            .archive_size
            .map(format_size)
            .unwrap_or_else(|| "—".into());
        let ratio = match st.archive_size {
            Some(data) if st.unpacked_size > 0 => format!(
                "  ({:.0}%)",
                100.0 - data as f64 * 100.0 / st.unpacked_size as f64
            ),
            _ => String::new(),
        };
        format!("{size} → {packed}{ratio}")
    } else {
        String::new()
    };
    let selected = st.selected.len();
    let count = format!(
        "{} {}   ·   {} {}",
        st.rows.len(),
        tr("itens"),
        selected,
        tr("selecionados")
    );
    label(&count, rf(14.0, r.top, w * 0.36, r.bottom), subtle());
    label(&totals, rf(w * 0.36, r.top, w * 0.72, r.bottom), subtle());
    let hover = st
        .hot
        .and_then(|i| st.hits.get(i))
        .and_then(|(_, action)| hint(*action));
    let notice = hover.as_deref().unwrap_or(&st.status);
    if encrypted() {
        let unlocked = !s().extract_password.is_empty();
        let tag = if unlocked {
            "Senha definida"
        } else {
            "Criptografado"
        };
        symbol(
            if unlocked { '\u{e785}' } else { '\u{e72e}' },
            rf(w * 0.72, r.top, w * 0.72 + 23.0, r.bottom),
            subtle(),
        );
        label(
            &if notice.is_empty() {
                tr(tag)
            } else {
                notice.to_owned()
            },
            rf(w * 0.72 + 25.0, r.top, w - 12.0, r.bottom),
            subtle(),
        );
    } else if !notice.is_empty() {
        label(notice, rf(w * 0.72, r.top, w - 12.0, r.bottom), subtle());
    }
}
