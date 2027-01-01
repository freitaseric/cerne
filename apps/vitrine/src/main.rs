//! Os componentes da Seiva, para ver e experimentar: ./app.sh dev vitrine
#![cfg_attr(target_os = "none", no_std, no_main)]
use seiva::prelude::*;

seiva::app! { id: "vitrine", title: "Vitrine", size: (420, 560), content: vitrine }

fn vitrine(ui: &mut Ui) {
    // `saved` continua depois de um hot reload.
    let escuro = ui.saved("escuro", || false);
    let pagina = ui.saved("pagina", || 0usize);
    let dialogo = ui.saved("dialogo", || false);
    let aviso = ui.saved("aviso", || false);
    ui.set_theme(if escuro.get() { Theme::DARK } else { Theme::LIGHT });

    ui.stack(Modifier::new().fill(), |ui| {
        ui.column(Modifier::new().fill(), |ui| {
            ui.top_bar("Vitrine", |ui| {
                ui.text("Escuro");
                ui.switch(escuro.get(), move |v| escuro.set(v));
            });
            ui.tabs(&["Controles", "Animação"], pagina.get().min(1), move |p| pagina.set(p));
            ui.scroll_column(Modifier::new().fill_width().weight(1).padding(16).gap(14), |ui| {
                if pagina.get() == 0 {
                    controles(ui, move || dialogo.set(true), move || aviso.set(true));
                } else {
                    animacao(ui);
                }
            });
        });
        if pagina.get() != 0 {
            let canto = Modifier::new().fill().padding(16).align(Align::End).arrange(Arrange::End);
            ui.column(canto, |ui| ui.fab("+", || {}));
        }
        if aviso.get() {
            ui.every(2500, move || aviso.set(false));
            ui.snackbar("Guardado!");
        }
        if dialogo.get() {
            ui.dialog("Apagar tudo?", move || dialogo.set(false), |ui| {
                ui.text("Não há como desfazer.");
                ui.row(Modifier::new().fill_width().gap(8).arrange(Arrange::End), |ui| {
                    ui.text_button("Cancelar", move || dialogo.set(false));
                    ui.button("Apagar", move || dialogo.set(false));
                });
            });
        }
    });
}

fn controles(ui: &mut Ui, perguntar: impl Fn() + 'static, guardar: impl Fn() + 'static) {
    let nome = ui.saved("nome", String::new);
    let volume = ui.saved("volume", || 40u32);
    let avisos = ui.saved("avisos", || true);
    let tamanho = ui.saved("tamanho", || 1usize);

    ui.row(Modifier::new().gap(8), |ui| {
        ui.button("Guardar", guardar);
        ui.tonal_button("Apagar", perguntar);
        ui.outlined_button("Limpar", move || nome.set(String::new()));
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
