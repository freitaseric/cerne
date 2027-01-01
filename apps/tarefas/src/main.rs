//! Uma lista de tarefas, guardada entre uma execução e outra.
#![cfg_attr(target_os = "none", no_std, no_main)]
use seiva::prelude::*;

seiva::app! { id: "tarefas", title: "Tarefas", size: (380, 420), content: tarefas }

const ARQUIVO: &str = "tarefas.txt";

#[derive(Clone)]
struct Tarefa {
    id: u32,
    texto: String,
    feita: bool,
}

/// Uma tarefa por linha: "x texto" se já foi feita, "- texto" se não.
fn carregar() -> Vec<Tarefa> {
    let texto = storage::load(ARQUIVO).unwrap_or_default();
    let linhas = texto.lines().filter_map(|l| l.split_once(' ')).enumerate();
    linhas.map(|(i, (marca, t))| Tarefa { id: i as u32, texto: t.into(), feita: marca == "x" }).collect()
}
fn salvar(lista: &[Tarefa]) -> Result<(), String> {
    let linhas = lista.iter().map(|t| format!("{} {}\n", if t.feita { "x" } else { "-" }, t.texto));
    storage::save(ARQUIVO, &linhas.collect::<String>())
}

fn tarefas(ui: &mut Ui) {
    let lista = ui.remember(carregar);
    let nova = ui.saved("nova", String::new);
    let erro = ui.remember(|| None::<String>);

    // Toda mudança passa por aqui, para ser guardada na hora.
    let mudar = move |f: &dyn Fn(&mut Vec<Tarefa>)| {
        lista.update(|l| f(l));
        erro.set(lista.with(|l| salvar(l)).err());
    };
    let adicionar = move || {
        let texto = nova.get().trim().to_string();
        if !texto.is_empty() {
            mudar(&|l| {
                let id = l.iter().map(|t| t.id + 1).max().unwrap_or(0);
                l.push(Tarefa { id, texto: texto.clone(), feita: false });
            });
            nova.set(String::new());
        }
    };

    ui.column(Modifier::new().fill().padding(16).gap(10), |ui| {
        let (feitas, total) = lista.with(|l| (l.iter().filter(|t| t.feita).count(), l.len()));
        ui.title("Tarefas");
        ui.progress(feitas as u32, total as u32);

        ui.row(Modifier::new().fill_width().gap(8).align(Align::Center), |ui| {
            let campo = Modifier::new().weight(1);
            ui.text_field_submit(campo, &nova.get(), "O que falta fazer?", move |t| nova.set(t), adicionar);
            ui.button("Adicionar", adicionar);
        });

        ui.scroll_column(Modifier::new().fill_width().weight(1).gap(2), |ui| {
            if total == 0 {
                ui.text_with(Modifier::new().color(theme::FAINT), "Nenhuma tarefa. Aproveite!");
            }
            for t in lista.get() {
                ui.key(t.id, |ui| linha(ui, &t, mudar));
            }
        });

        let resumo = match erro.get() {
            Some(e) => (theme::DANGER, format!("Não foi possível guardar: {e}")),
            None => (theme::FAINT, format!("{feitas} de {total} feitas")),
        };
        ui.text_with(Modifier::new().color(resumo.0), resumo.1);
    });
}

fn linha(ui: &mut Ui, t: &Tarefa, mudar: impl Fn(&dyn Fn(&mut Vec<Tarefa>)) + Copy + 'static) {
    let id = t.id;
    ui.row(Modifier::new().fill_width().gap(8).align(Align::Center), |ui| {
        ui.checkbox("", t.feita, move |feita| {
            mudar(&|l| l.iter_mut().filter(|t| t.id == id).for_each(|t| t.feita = feita))
        });
        let cor = if t.feita { theme::FAINT } else { theme::INK };
        ui.text_with(Modifier::new().weight(1).color(cor).strike(t.feita), &*t.texto);
        ui.outlined_button("×", move || mudar(&|l| l.retain(|t| t.id != id)));
    });
}

// O painel de testes do Cerne também roda estes: ./run.sh test
#[cfg(test)]
mod tests {
    use super::*;
    use seiva::TestWindow;

    #[test]
    fn adicionar_marcar_e_remover() {
        std::env::set_var("SEIVA_DATA", std::env::temp_dir().join(format!("tarefas-{}", std::process::id())));
        let mut w = TestWindow::new(380, 420, tarefas);
        w.click("O que falta fazer?");
        w.type_text("comprar ração\nvacinar o gado\n");
        w.click("comprar ração"); // o texto não é clicável
        assert!(w.texts().contains(&"0 de 2 feitas".into()));
        w.click("×"); // da primeira
        assert!(!w.texts().contains(&"comprar ração".into()));
        // Outra janela encontra o que foi guardado.
        let w = TestWindow::new(380, 420, tarefas);
        assert!(w.texts().contains(&"vacinar o gado".into()));
    }
}
