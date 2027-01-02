//! Os componentes da Seiva, para ver e experimentar: ./app.sh dev vitrine
#![cfg_attr(target_os = "none", no_std, no_main)]
use seiva::prelude::*;

seiva::app! { id: "vitrine", title: "Vitrine", size: (420, 560), min_size: (380, 320), content: vitrine }

const PAGINAS: [&str; 6] = ["Controles", "Texto", "Lista", "Imagens", "Animação", "Aparência"];
const ARQUIVO: &str = "notas.txt";
const EXEMPLO: &str = "Selecione com o mouse, ou com Shift e as setas.\n\
    Dois cliques selecionam uma palavra.\n\n\
    \tCtrl+C copia, Ctrl+V cola, Ctrl+Z desfaz.\n\
    O botão direito abre um menu.\n";

#[derive(Clone, Copy)]
enum Pergunta {
    Apagar,
    Renomear,
    Salvar,
}

fn vitrine(ui: &mut Ui) {
    // `saved` continua depois de um hot reload.
    let escuro = ui.saved("escuro", || false);
    let pagina = ui.saved("pagina", || 0usize);
    let nome = ui.saved("nome", String::new);
    let texto = ui.saved("texto", || Document::new(storage::load(ARQUIVO).unwrap_or_else(|| EXEMPLO.into())));
    let item = ui.saved("item", || None::<usize>);
    let salvo = ui.remember(|| texto.with(|t| t.version()));
    let pergunta = ui.remember(|| None::<Pergunta>);
    let aviso = ui.remember(|| None::<String>);
    ui.set_theme(if escuro.get() { Theme::DARK } else { Theme::LIGHT });

    let mudou = texto.with(|t| t.version()) != salvo.get();
    let salvar = move || match texto.with(|t| storage::save(ARQUIVO, t.text())) {
        Ok(()) => {
            salvo.set(texto.with(|t| t.version()));
            aviso.set(Some("Salvo!".into()));
        }
        Err(e) => aviso.set(Some(format!("Não foi possível salvar: {e}"))),
    };
    ui.window_title(match (pagina.get(), item.get()) {
        (1, _) => format!("{}{ARQUIVO} - Vitrine", if mudou { "* " } else { "" }),
        (2, Some(i)) => format!("Item {} - Vitrine", i + 1),
        _ => "Vitrine".into(),
    });
    ui.on_close(move || if mudou { pergunta.set(Some(Pergunta::Salvar)) } else { seiva::quit() });
    ui.menu("Arquivo", |m| {
        m.item("Salvar", "Ctrl+S", salvar);
        m.separator();
        m.item("Sair", "Ctrl+Q", move || if mudou { pergunta.set(Some(Pergunta::Salvar)) } else { seiva::quit() });
    });
    ui.menu("Editar", |m| editar(m, texto));
    ui.menu("Exibir", |m| {
        for (i, nome) in PAGINAS.into_iter().enumerate() {
            m.item(nome, &format!("Ctrl+{}", i + 1), move || pagina.set(i));
        }
        m.separator();
        m.item("Tema escuro", "Ctrl+D", move || escuro.update(|e| *e = !*e));
    });

    ui.stack(Modifier::new().fill(), |ui| {
        ui.column(Modifier::new().fill(), |ui| {
            ui.top_bar("Vitrine", |ui| {
                ui.text("Escuro");
                ui.switch(escuro.get(), move |v| escuro.set(v));
            });
            // Com espaço, as páginas vão para o lado.
            let larga = ui.window_size().0 >= 640;
            if !larga {
                ui.tabs(&PAGINAS, pagina.get().min(5), move |p| pagina.set(p));
            }
            ui.row(Modifier::new().fill_width().weight(1), |ui| {
                if larga {
                    let lado = Modifier::new().width(150).fill_height().background(ui.theme().surface_container);
                    let escolher = move |p: Option<usize>| p.into_iter().for_each(|p| pagina.set(p));
                    ui.list(lado, PAGINAS.len(), 36, Some(pagina.get()), escolher, |ui, i| ui.text(PAGINAS[i]));
                }
                let m = Modifier::new().weight(1).fill_height();
                match pagina.get() {
                    1 => ui.column(m.padding(16).gap(10), |ui| bloco(ui, texto)),
                    2 => lista(ui, m, item, aviso),
                    3 => ui.scroll_column(m.padding(16).gap(14), imagens),
                    4 => ui.scroll_column(m.padding(16).gap(14), animacao),
                    5 => ui.scroll_column(m.padding(16).gap(14), aparencia),
                    _ => ui.scroll_column(m.padding(16).gap(14), |ui| controles(ui, nome, pergunta, aviso)),
                }
            });
        });
        if pagina.get() == 4 {
            let canto = Modifier::new().fill().padding(16).align(Align::End).arrange(Arrange::End);
            ui.column(canto, |ui| ui.fab("+", || {}));
        }
        if let Some(a) = aviso.get() {
            ui.every(2500, move || aviso.set(None));
            ui.snackbar(a);
        }
        match pergunta.get() {
            Some(Pergunta::Apagar) => ui.ask("Apagar tudo?", "Não há como desfazer.", &["Cancelar", "Apagar"], move |r| {
                pergunta.set(None);
                if r == Some(1) {
                    nome.set(String::new());
                }
            }),
            Some(Pergunta::Renomear) => ui.prompt("Novo nome", &nome.get(), ["Cancelar", "Renomear"], move |r| {
                pergunta.set(None);
                r.into_iter().for_each(|n| nome.set(n));
            }),
            Some(Pergunta::Salvar) => {
                let respostas = ["Cancelar", "Não salvar", "Salvar"];
                ui.ask("Salvar o texto?", "Ele mudou desde a última vez.", &respostas, move |r| {
                    pergunta.set(None);
                    if r == Some(2) {
                        salvar();
                    }
                    if r.is_some_and(|r| r > 0) {
                        seiva::quit();
                    }
                });
            }
            None => {}
        }
    });
}

/// O mesmo menu no topo e no botão direito
fn editar(m: &mut Menu, texto: State<Document>) {
    let (desfaz, refaz, nada) = texto.with(|t| (t.can_undo(), t.can_redo(), t.selection().is_empty()));
    let mut item = |nome, tecla, pode, comando| match pode {
        true => m.item(nome, tecla, move || seiva::edit(comando)),
        false => m.disabled_item(nome, tecla),
    };
    item("Desfazer", "Ctrl+Z", desfaz, Edit::Undo);
    item("Refazer", "Ctrl+Shift+Z", refaz, Edit::Redo);
    item("Recortar", "Ctrl+X", !nada, Edit::Cut);
    item("Copiar", "Ctrl+C", !nada, Edit::Copy);
    item("Colar", "Ctrl+V", true, Edit::Paste);
    item("Selecionar tudo", "Ctrl+A", true, Edit::SelectAll);
}

fn bloco(ui: &mut Ui, texto: State<Document>) {
    let busca = ui.saved("busca", String::new);
    let achou = ui.remember(|| true);
    let proxima = move || {
        texto.update(|t| {
            let onde = t.find(&busca.get(), t.selection().end);
            achou.set(onde.is_some());
            onde.into_iter().for_each(|o| t.select(o));
        })
    };
    ui.row(Modifier::new().fill_width().gap(8).align(Align::Center), |ui| {
        ui.text_field_submit(Modifier::new().weight(1), &busca.get(), "Buscar no texto", move |t| busca.set(t), proxima);
        ui.tonal_button("Próxima", proxima);
    });
    let area = Modifier::new().fill_width().weight(1).autofocus().context_menu(move |m| editar(m, texto));
    ui.text_area(area, texto, "Escreva alguma coisa");
    let (linha, coluna) = texto.with(|t| t.position());
    let escolhidas = texto.with(|t| t.text()[t.selection()].chars().count());
    let estado = match escolhidas {
        _ if !achou.get() => "Não encontrado".into(),
        0 => format!("Linha {linha}, coluna {coluna}"),
        n => format!("{n} selecionados"),
    };
    ui.text_with(Modifier::new().color(ui.theme().on_surface_variant), estado);
}

fn lista(ui: &mut Ui, m: Modifier, item: State<Option<usize>>, aviso: State<Option<String>>) {
    let abrir = move || aviso.set(item.get().map(|i| format!("Item {} aberto", i + 1)));
    let m = m.autofocus().on_double_click(abrir).on_key(move |tecla| if tecla == key::ENTER { abrir() });
    let m = m.context_menu(move |m| match item.get() {
        Some(i) => m.item(format!("Abrir item {}", i + 1), "Enter", abrir),
        None => m.disabled_item("Abrir", "Enter"),
    });
    let apagado = ui.theme().on_surface_variant;
    ui.list(m, 10_000, 28, item.get(), move |i| item.set(i), |ui, i| {
        ui.text_with(Modifier::new().weight(1), format!("Item {}", i + 1));
        ui.text_with(Modifier::new().color(apagado), format!("{} KB", i * 7919 % 1000));
    });
}

fn imagens(ui: &mut Ui) {
    let quadro = ui.remember(paisagem);
    ui.text("A imagem cabe no espaço que houver:");
    ui.image(Modifier::new().fill_width().height(ui.window_size().1 / 3), &quadro.get());
    ui.row(Modifier::new().gap(12).align(Align::Center), |ui| {
        for lado in [96, 48, 24] {
            ui.image(Modifier::new().size(lado, lado), &quadro.get());
        }
    });
}
/// Um pôr do sol, calculado ponto a ponto. Os cantos são transparentes.
fn paisagem() -> Image {
    const L: i32 = 480;
    const A: i32 = 320;
    let ponto = |i: i32| {
        let (x, y) = (i % L, i / L);
        let do_sol = (x - 330) * (x - 330) + (y - 150) * (y - 150);
        let morro = |meio: i32, alto: i32, largo: i32| y > alto + (x - meio) * (x - meio) / largo;
        let cor = match () {
            _ if morro(120, 200, 260) => mix(0x2E6B52, 0x17402F, (y - 180).clamp(0, 255) as u32),
            _ if morro(390, 190, 420) => mix(0x4E8C6A, 0x2A5A45, (y - 180).clamp(0, 255) as u32),
            _ if do_sol < 42 * 42 => 0xFFF1C9,
            _ => mix(0x5B5EA6, 0xF7A66B, (y * 255 / 230) as u32),
        };
        let (cx, cy) = ((24 - x).max(x - (L - 25)).max(0), (24 - y).max(y - (A - 25)).max(0));
        // O alfa vai em cima da cor; no canto redondo, diminui em três pontos.
        let fora = (cx * cx + cy * cy - 23 * 23) / 46;
        ((255 - (fora * 85).clamp(0, 255)) as u32) << 24 | cor
    };
    Image::new(L, A, (0..L * A).map(ponto).collect())
}

fn controles(ui: &mut Ui, nome: State<String>, pergunta: State<Option<Pergunta>>, aviso: State<Option<String>>) {
    let volume = ui.saved("volume", || 40u32);
    let avisos = ui.saved("avisos", || true);
    let tamanho = ui.saved("tamanho", || 1usize);

    ui.row(Modifier::new().gap(8), |ui| {
        ui.button("Guardar", move || aviso.set(Some("Guardado!".into())));
        ui.tonal_button("Apagar", move || pergunta.set(Some(Pergunta::Apagar)));
        ui.outlined_button("Renomear", move || pergunta.set(Some(Pergunta::Renomear)));
        ui.text_button("Ajuda", || {});
    });
    ui.text_field(Modifier::new().fill_width(), &nome.get(), "Seu nome", move |t| nome.set(t));
    ui.card(Modifier::new().fill_width().gap(10), |ui| {
        ui.text(format!("Volume: {}", volume.get()));
        ui.slider(volume.get(), 100, move |v| volume.set(v));
        ui.progress(volume.get(), 100);
    });
    ui.row(Modifier::new().gap(8), |ui| {
        for (i, t) in ["Pequeno", "Médio", "Grande"].into_iter().enumerate() {
            ui.chip(t, tamanho.get() == i, move || tamanho.set(i));
        }
    });
    ui.list_item("Notificações", "Avisar quando terminar", |ui| {
        ui.switch(avisos.get(), move |v| avisos.set(v));
    });
    ui.checkbox("Lembrar de mim", avisos.get(), move |v| avisos.set(v));
    ui.radio("Lista", tamanho.get() == 0, move || tamanho.set(0));
    ui.radio("Grade", tamanho.get() != 0, move || tamanho.set(1));
}

fn animacao(ui: &mut Ui) {
    let direita = ui.saved("direita", || false);
    let x = ui.animate_with(if direita.get() { 1000 } else { 0 }, 600, easing::OVERSHOOT);
    ui.button("Mover", move || direita.update(|d| *d = !*d));

    // Desenhado pixel a pixel
    let t = ui.theme();
    ui.canvas(Modifier::new().height(64), move |c, r| {
        let bola = rect(r.x + 16 + (r.w - 80) * x / 1000, r.y + 8, 48, 48);
        c.round(bola, 12 + x.clamp(0, 1000) * 12 / 1000, t.primary, 255, None);
    });

    let tempo = ui.frame_ms();
    ui.canvas(Modifier::new().height(80), move |c, r| {
        for i in 0..12 {
            // Uma onda triangular, sem ponto flutuante
            let fase = (tempo / 4 + i as u64 * 40) % 480;
            let altura = 12 + fase.min(480 - fase) as i32 / 4;
            let barra = rect(r.x + i * 32, r.y + r.h - altura, 20, altura);
            c.round(barra, 6, mix(t.primary, t.secondary_container, i as u32 * 20), 255, None);
        }
    });
    ui.row(Modifier::new().gap(12).align(Align::Center), |ui| {
        ui.spinner();
        ui.text("Trabalhando...");
    });
    ui.grid(3, 6, 8, |ui, i| {
        ui.card(Modifier::new().fill_width(), |ui| ui.title(format!("{}", i + 1)));
    });
}

fn aparencia(ui: &mut Ui) {
    let apagado = ui.theme().on_surface_variant;
    ui.column(Modifier::new().gap(4), |ui| {
        ui.title("Título: Avião, Tábua");
        ui.heading("Cabeçalho: Configurações do sistema");
        ui.text("Texto: a rápida raposa marrom, 1.234,56");
        ui.text_with(Modifier::new().style(style::STRONG), "Destaque: a rápida raposa marrom");
        ui.caption("Legenda: explica o que está acima");
        ui.text_with(Modifier::new().mono(), "Código: if x != 0 { O0 Il1 }");
        let m = Modifier::new().width(240).one_line().color(apagado);
        ui.text_with(m, "Uma linha só, cortada onde o espaço acaba");
    });
    ui.grid(5, seiva::ICONS.len() + 1, 8, |ui, i| {
        ui.column(Modifier::new().fill_width().gap(2).align(Align::Center), |ui| {
            // O último é o de programas sem ícone próprio.
            let nome = seiva::ICONS.get(i).copied().unwrap_or("outros");
            ui.icon(Modifier::new().size(48, 48), nome);
            ui.caption(nome);
        });
    });
    ui.row(Modifier::new().gap(8).align(Align::Center), |ui| {
        for s in Symbol::ALL {
            ui.symbol(Modifier::new(), s);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use seiva::TestWindow;

    /// tests/features/appearance.py espera estes mesmos pontos na tela do Cerne.
    #[test]
    fn todas_as_paginas_aparecem() {
        let mut w = TestWindow::new(420, 560, vitrine);
        let mut vistas = Vec::new();
        for i in 1..=PAGINAS.len() {
            w.keys(&format!("Ctrl+{i}"));
            assert!(w.texts().contains(&PAGINAS[i - 1].into()));
            vistas.push(w.pixels());
            assert!(vistas[..i - 1].iter().all(|v| *v != vistas[i - 1]));
        }
        if let Ok(arquivo) = std::env::var("VITRINE_PONTOS") {
            let pontos: Vec<u8> = vistas[5].iter().flat_map(|p| p.to_be_bytes()[1..].to_vec()).collect();
            std::fs::write(arquivo, pontos).unwrap();
        }
    }
}
