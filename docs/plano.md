# Plano do Cerne

**Objetivo.** Um sistema independente, com ecossistema próprio, para PCs x86_64
(Intel e AMD). Instala-se no disco como um Linux, mas usa-se como um macOS: tudo
pela interface gráfica, com o terminal como opção e nunca como requisito.

**Primeiro marco.** Num PC com UEFI, disco NVMe ou SATA e teclado USB: iniciar
pelo instalador, instalar, reiniciar sem a mídia e usar o desktop. Primeiro no
QEMU, depois num PC de verdade. São as features 1 a 5, 9 a 11 e 14.

## Andamento

Atualizado pela sessão que coordena os agentes.

| Parte | Situação |
|---|---|
| F1 | Na `main`, PR #7 |
| F2 | Na `main`, PR #9 |
| 1 | Na `main`, PR #10. Falta testar num PC de verdade |
| F3 | Na `main`, PR #11 |
| 2 | Na `main`, PR #12 |
| 3 | Na `main`, PR #15 |
| 4 | Na `main`, PR #17. Falta testar num PC de verdade |
| 5 | Na `main`, PR #16. Falta testar num PC de verdade |
| 9 | Na `main`, PR #14 |
| 10 | Na `main`, PR #13 |
| 6 | Na `main`, PR #18. Falta testar num PC de verdade |
| 11 | Na `main`, PR #19 |
| 13 | Na `main`, PR #20 |
| 7 | Na `main`, PR #21. Falta testar num PC de verdade |
| 12 | Na `main`, PR #22 |
| 8 | Na `main`, PR #23 |
| 14 | Na `main`, PR #24. Falta testar num PC de verdade |
| 16 | Na `main`, PR #25. Falta testar num PC de verdade |
| 15, 17, 18, 19 | Em andamento |
| Demais | Na fila |

## Como rodar os agentes

1. Faça a **fundação** (F1, depois F2 e F3) e junte na `main`. Ela existe para
   que as outras features não mexam nos mesmos arquivos.
2. Abra um worktree por feature a partir de `origin/main` atualizada. Dentro de
   uma onda, a ordem dos merges é livre.
3. Rode no máximo **4 agentes ao mesmo tempo** neste Mac (10 núcleos, 16 GB). O
   QEMU emula x86 por software, e os testes do desktop têm esperas fixas: com a
   máquina cheia, falham sem haver bug.

Pedido para cada agente:

> Faça a feature N de docs/plano.md, do começo ao PR, sem parar para me chamar.
> Siga "Autonomia" e "Regras para todos" do plano, e o CLAUDE.md. Você pode
> fazer commits, push do seu branch e abrir o PR. Não faça merge.

Antes de sair de perto, o que o texto não resolve: pedidos de permissão do Claude
Code param o agente. Deixe as sessões no modo automático e confira em uma delas
que `git push` e `gh pr list` funcionam; no sandbox, os dois podem falhar. Para a
feature 1, instale o alvo `x86_64-unknown-uefi` com o rustup.

### Autonomia

O agente **nunca para para perguntar**. Não usa perguntas, não espera aprovação
no meio e não termina com "quer que eu continue?". Ele decide, registra e segue.

- **Dúvida de projeto:** escolha a opção mais simples que cumpre o "Pronto
  quando" e seja fácil de desfazer. Anote em "Decisões" no PR: o que escolheu,
  a alternativa e o motivo.
- **Precisa de arquivo de outra feature:** faça a menor mudança possível, em um
  commit separado, e cite no PR. Não refatore o que é dos outros.
- **Dependência ainda fora da `main`:** junte o branch dela no seu e diga isso no
  PR. Se ela nem começou, trabalhe contra o contrato em `abi` com uma imitação.
- **Teste falhou:** rode de novo sozinho, para separar bug de máquina cheia. Se
  falha também na `main`, registre e siga. Nunca apague, pule ou afrouxe um teste
  para ele passar.
- **Travou:** depois de três tentativas realmente diferentes, corte o escopo.
  Entregue o que funciona em um PR de rascunho, com o que falta, o que tentou e o
  erro exato. Um PR honesto pela metade vale mais que uma espera.
- **Ação negada ou sem acesso:** não contorne a proteção. Siga com o que não
  depende dela. Se for o push, deixe os commits no branch local e relate.
- **Fim:** PR aberto com resumo, decisões, resultado real dos testes e pendências.

Autonomia não inclui o que não dá para desfazer. Sem perguntar e **sem fazer**:
merge, push na `main`, `push --force`, apagar branch ou worktree dos outros,
publicar versões, e escrever em qualquer disco real. Testes usam só imagens em
`build/`. Se a feature parecer exigir algo disso, deixe no PR como pendência.

### Regras para todos

- **Arquivos.** Cada feature é dona dos seus, na coluna "Arquivos". Para mexer nos
  de outra, veja "Autonomia".
- **Pontos comuns.** Só se acrescenta uma linha em: `abi` (número da chamada),
  `dispatch` em `syscall.rs`, tabela de drivers, lista do `selftest`.
- **`Cargo.lock`.** Em conflito, fique com o da `main` e compile de novo.
- **Programa novo** é uma pasta em `system/`, nunca em `user/`. Interface com Seiva.
- **Números das chamadas de sistema**, já reservados: 34 `DmaAddress` (F3),
  35 `Rename`, 36 `FileInfo`, 37 `DiskInfo` (2), 38 `InstallDisk` (14),
  39 `Power` (16), 40 `SpawnLimited` (17).
- **Teste.** Cada feature traz o seu em `tests/features/<nome>.py`, ou testes de
  biblioteca quando não depende do sistema.
- **README.** Cada PR corrige só as frases que ele tornou falsas.

## Fundação: um agente por vez em F1; depois F2 e F3 em paralelo

### F1. Programas e testes que não colidem

Hoje, todo programa novo mexe em `run.sh` (`PROGRAMS`), em `user/Cargo.toml` e em
posições fixas nos testes. Além disso, o kernel aceita 16 módulos e já usa 12.

- `default-members = ["kernel", "system/*", "user"]` (o Cargo aceita), e
  `PROGRAMS` montado a partir das pastas.
- `MAX_MODULES` de 16 para 64, e com ele o vetor `reserved` em `main.rs`.
- `abi/src/lib.rs` dividido por área: `gui.rs`, `block.rs`, `input.rs`.
- Testes acham processos por nome (`/sys/tasks`) e janelas pelo título, que o
  desktop escreve no log. Acabam os "processos 3, 5 e 7" e as coordenadas fixas.
- `./run.sh test <nome>` roda só `tests/features/<nome>.py`.

*Pronto quando:* uma pasta nova em `system/` aparece em `/bin` sem editar mais
nada, e a suíte inteira passa.

### F2. Desktop em módulos e protocolo de janelas 2

Arquivos: `user/src/bin/desktop/`, `abi/src/gui.rs`, `user/src/ui.rs`, `canvas/`,
`seiva/src/platform.rs`.

- Separar `desktop/main.rs` em `windows.rs`, `draw.rs`, `input.rs`, `dock.rs` e
  `menu.rs`, sem mudar o comportamento.
- Definir em `abi::gui` o que várias features vão usar:
  - evento `Resize`; o programa responde com a operação `RESIZE` e memória nova;
  - movimento do mouse sem botão, botão direito e forma do ponteiro;
  - operações de área de transferência: guardar e ler texto;
  - operação `MENU` (menus do programa) e evento `Menu(id)`;
  - operação `NOTIFY` e evento `SettingsChanged`;
  - opções da janela: tamanho mínimo, tamanho fixo, sem barra de título.
- Implementar já a área de transferência, o botão direito e o movimento. O resto
  responde `Invalid` até a feature dona chegar.
- `canvas::text_width`, usado por todos no lugar de "letras × 8", para a feature
  12 trocar a fonte sem tocar nos outros.

*Pronto quando:* os testes atuais passam sem mudança visual, e um teste copia
texto de um programa para outro.

### F3. Plataforma de drivers

Arquivos: `kernel/src/drivers/`, `kernel/src/arch/{interrupts.rs,entry.s}`,
`kernel/src/mm/shared.rs`, `abi/src/driver.rs`.

Processos de driver hoje só recebem portas e interrupções antigas. NVMe, SATA,
USB, rede e som precisam de memória do dispositivo, DMA e MSI.

- **Memória do dispositivo:** entregue como descritor, mapeada sem cache.
- **DMA:** `DmaAddress` dá o endereço físico de cada página de uma memória
  compartilhada, só para drivers. Todos esses dispositivos aceitam listas de
  páginas de 4 KiB, então não é preciso memória contígua.
- **MSI** com APIC local, em vez de linhas do PIC: no UEFI, descobrir a linha
  exigiria interpretar código ACPI.
- **Morte do driver:** o kernel desliga o *bus mastering* do dispositivo **antes**
  de liberar a memória. Sem isso, o dispositivo escreve em páginas já reusadas.
- **Tabela de drivers:** uma linha por driver, com classe PCI, programa e tipo
  (`Block`, `Input`, `Server`). `Input` escreve no `/dev/input` que o PS/2 já usa;
  `Server` publica um nome que só o kernel pode registrar, como `dev:net0`.
- Mensagens entre placa e pilha de rede em `abi::net`, para 6 e 8 não se esperarem.

*Pronto quando:* um driver de teste usa um dispositivo do QEMU com DMA e MSI,
é morto no meio de uma transferência e volta, sem vazar memória.

*Custo:* sem IOMMU, um driver com DMA pode escrever em qualquer lugar. Reiniciar
após uma falha continua funcionando, mas o isolamento desses drivers é menor.

## Onda 1: independentes entre si

| # | Feature | Arquivos | Pronto quando |
|---|---|---|---|
| 1 | **Boot UEFI próprio.** Carregador em Rust, sem GRUB, lê kernel e programas da partição de boot e passa tela, mapa de memória e endereço do ACPI. `-kernel` continua para testes | `boot/` (novo), `arch/boot.s`, `multiboot.rs`, `linker.ld`, `kernel_main` | O QEMU com firmware UEFI chega ao desktop sem `-kernel` |
| 2 | **Sistema de arquivos 2.** Arquivos acima de 4 MiB, renomear, data de modificação, espaço livre, diário contra queda de energia. Converte ou ainda lê discos `CERNEFS1` | `kernel/src/fs/`, `file.rs` | Cortar a energia em 100 pontos de uma escrita nunca corrompe o disco |
| 3 | **NVMe** | `system/nvme/` | Os testes de disco passam com `-device nvme` |
| 4 | **SATA (AHCI)** | `system/ahci/` | O mesmo, com `-device ahci` |
| 5 | **USB (xHCI): teclado e mouse**, com hubs e conexão a quente | `system/usb/` | O teste do desktop passa só com `usb-kbd` e `usb-mouse` |
| 6 | **Rede cabeada**, Intel e1000e primeiro | `system/ethernet/` | Envia e recebe quadros no QEMU |
| 7 | **Som (Intel HDA)** e servidor que mistura o áudio dos programas | `system/audio/` | Um tom sai certo no arquivo do `-audiodev wav` |
| 8 | **Pilha TCP/IP:** ARP, IPv4, DHCP, DNS, UDP, TCP. Lógica em biblioteca, testada no PC | `net/` (novo), `system/net/` | Testes com perda e reordenação de pacotes passam |
| 9 | **Seiva para aplicativos de verdade:** seleção, copiar e colar, desfazer, menus, atalhos, janelas que mudam de tamanho, listas longas | `seiva/` | Testes em `seiva/tests`, e `vitrine` redimensiona |
| 10 | **Janelas:** redimensionar, minimizar, maximizar, encaixar nos lados, sombras, cantos redondos, animações | `desktop/{windows,draw}.rs` | Teste arrasta a borda e o programa se redesenha |
| 11 | **Dock e barra de menus:** aplicativos abertos e fixados, menus do programa ativo no topo, relógio, desligar | `desktop/{dock,menu}.rs` | Abre, troca e fecha aplicativos só pelo Dock |
| 12 | **Aparência:** fonte proporcional, ícones dos programas do sistema, leitor de PNG | `font/`, `canvas/`, `picture/` (novo) | PNGs de referência decodificam igual; arquivos ruins dão erro |
| 13 | **Pacotes assinados (Ed25519):** o instalador mostra quem publicou e recusa pacote alterado | `package/`, `tools/pack/`, `system/installer/` | Vetores da RFC 8032 passam; um byte trocado é recusado |

Lotes de 4, o mais valioso primeiro, sem dois agentes no desktop ao mesmo tempo:

1. 1 (UEFI), 2 (arquivos), 9 (Seiva), 10 (janelas)
2. 3 (NVMe), 5 (USB), 11 (Dock), 12 (aparência)
3. 4 (SATA), 6 (rede), 8 (TCP/IP), 13 (assinatura)
4. 7 (som), junto com o começo da onda 2

## Onda 2: depende da onda 1

| # | Feature | Depende de | Arquivos | Pronto quando |
|---|---|---|---|---|
| 14 | **Instalar no disco**, só em PCs com UEFI. Assistente gráfico: escolhe o disco, cria as partições, copia o sistema. Veja "Apagar um disco" abaixo | 1, 2 | `system/setup/`, `drivers/partition.rs`, `prepare_disk` | Instala em disco vazio e em disco usado, e o QEMU reinicia sem a mídia |
| 15 | **Mais de 4 GiB** de RAM e dispositivos acima desse endereço; limite de memória por programa maior | 1 | `kernel/src/mm/`, `display.rs`, `pci.rs` | Com `-m 8G`, um teste usa memória acima de 4 GiB |
| 16 | **Energia:** desligar e reiniciar de verdade. Hoje "Shut down" só para a CPU | 1 | `kernel/src/acpi.rs` | O QEMU termina ao desligar e volta ao desktop ao reiniciar, sem `exit=qemu` |
| 17 | **Permissões de aplicativos:** cada um vê só os próprios dados. Teclado global, rede e arquivos do usuário exigem autorização | 2, 13 | `kernel/src/policy.rs`, `process.rs`, manifesto | Um aplicativo hostil falha ao ler `/dev/input`, ler dados de outro e matar processos |
| 18 | **Arquivos**, no estilo do Finder: barra lateral, ícones e lista, copiar, mover, renomear, lixeira | 2, 9 | `system/files/` | Teste copia, move, renomeia, apaga e restaura da lixeira |
| 19 | **Ajustes:** tema claro e escuro, papel de parede, teclado, data e hora, armazenamento, sobre | 9, 11, 12 | `system/settings/`, `desktop/draw.rs` | O tema muda nos programas abertos e continua após reiniciar |
| 20 | **Editor de texto** com desfazer, busca e vários arquivos | 9 | `system/editor/` | Os testes do editor atual passam, e desfazer e busca têm os seus |
| 21 | **Busca global e notificações**, no estilo do Spotlight | 10, 11 | `system/search/`, `desktop/notify.rs` | Um atalho abre um programa pelo nome; uma notificação aparece e some |
| 22 | **Monitor, Calculadora e Relógio** refeitos com Seiva | 9 | `system/{monitor,calculator,clock}/` | Fazem tudo o que os antigos fazem, e os antigos foram removidos |
| 23 | **Imagens e capturas de tela** | 9, 12 | `system/photos/`, `desktop/capture.rs` | Uma captura salva em PNG abre igual no visualizador |
| 24 | **Rede na interface e cliente HTTP** | 6, 8, 11 | `system/network/`, `net/src/http.rs` | Baixa um arquivo de um servidor local do teste e mostra o estado da rede |
| 25 | **Música** (WAV primeiro) | 7, 9 | `system/music/` | Toca, pausa e avança; o som confere no `-audiodev wav` |

### Apagar um disco (feature 14)

O instalador pode apagar um disco com dados, **só com confirmação explícita**:

- O assistente mostra nome, tamanho e o que encontrou no disco (partições, outro
  sistema). Nenhum disco usado vem selecionado.
- Para confirmar, a pessoa digita o nome do disco. Um clique não basta.
- O kernel só aceita apagar quando iniciou pela mídia de instalação. No sistema
  já instalado, nenhum programa consegue pedir isso.
- Nada é escrito antes da confirmação. Mídia de instalação e discos removíveis
  são recusados.
- Fora desse caminho, vale a regra atual: disco desconhecido fica intacto. O PR da
  14 atualiza essa regra no CLAUDE.md e no README; nenhum outro PR mexe nela.

*Testes:* cancelar em qualquer passo deixa a imagem do disco idêntica, byte a
byte; o pedido é recusado no sistema instalado e com o nome errado.

## Onda 3: o ecossistema

| # | Feature | Depende de | Arquivos | Pronto quando |
|---|---|---|---|---|
| 26 | **Loja:** catálogo por HTTP, instala e atualiza. A assinatura garante o pacote, então HTTPS não bloqueia a primeira versão | 13, 17, 24 | `system/store/` | Instala e atualiza de um servidor local do teste; pacote adulterado é recusado |
| 27 | **Atualização do sistema** com duas cópias: se a nova não inicia, volta à anterior | 13, 14, 24 | `system/update/`, `boot/` | Uma atualização quebrada de propósito volta sozinha à versão anterior |
| 28 | **Conta, login e bloqueio de tela** | 17, 19 | `system/login/` | Senha errada não entra; a senha não fica legível no disco |
| 29 | **Pendrives** (USB e FAT32) | 5, 18 | `system/usb/`, `kernel/src/fs/fat.rs` | Um arquivo gravado pelo Cerne é lido no Mac, e o contrário |
| 30 | **Português e inglês** na interface do sistema | 19 | textos em `system/` e `desktop/` | Trocar o idioma em Ajustes muda todos os programas do sistema |

A 30 mexe em muitos programas: faça por último, sozinha.

## Fora, por enquanto

- **Vários núcleos.** Todos os locks do kernel supõem uma CPU só. Mexe em tudo,
  então deve ser feito sozinho, com as ondas paradas.
- **Wi-Fi e Bluetooth.** Exigem firmware fechado e um driver por chip.
- **Aceleração gráfica.** Um driver por fabricante, cada um maior que o Cerne.
- **Navegador e HTTPS.** Dependem de criptografia e de um motor de páginas.
- **Programas de Linux.** Contraria a ideia de ecossistema próprio.

## Decisões tomadas

- **Ordem equilibrada:** o primeiro lote mistura base do sistema e interface.
- **Disco usado:** pode ser apagado, com confirmação explícita (feature 14).
- **Só UEFI** para instalar. A imagem para BIOS com GRUB (`./run.sh iso`)
  continua, mas sem instalar o sistema.
- **Agentes autônomos:** não param para perguntar.
- **Merge:** os agentes não fazem. A sessão que coordena junta cada PR na `main`
  depois que a suíte inteira passa com a `main` atual dentro do branch.
