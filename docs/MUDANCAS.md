# Reformulação do Screen Sharing (antes Screen Streaming) — o que foi feito e como

## Versão 2.1 — novo nome, atualização automática e foto de perfil

- **Novo nome: Screen Sharing.** Aparece no instalador, no atalho da área de
  trabalho e do menu Iniciar, na lista de programas do Windows, na janela, na
  bandeja e nas notificações. O executável agora é `Screen Sharing.exe`.
- **Quem tinha o Screen Streaming não precisa fazer nada:** o instalador da
  2.1 desinstala a versão antiga sozinho, remove os atalhos com o nome
  antigo e mantém as configurações (nome, som, último código…), porque o
  identificador interno do app continua o mesmo.
- **Atualização automática.** Ao abrir (e a cada 6 horas), o app consulta
  as versões publicadas no GitHub. Se houver uma nova, aparece "Nova versão
  disponível" com o botão "Atualizar agora": o app baixa a versão, confere a
  assinatura digital, encerra a transmissão em andamento e se reinstala,
  abrindo de novo sozinho. Atualizações só são aceitas se assinadas com a
  chave do autor.
- **Link fixo para baixar:**
  <https://github.com/GabrielGS-Camara/screen_streaming/releases/latest/download/Screen-Sharing-Setup.exe>
  sempre baixa a versão mais recente.
- **Lançar uma versão** virou um comando: `npm run release -- "O que mudou"`
  (`scripts/release.mjs`). Detalhes em [DESENVOLVIMENTO.md](DESENVOLVIMENTO.md).
- **Ícone do instalador:** o arquivo do instalador agora mostra o logo do app
  no Explorador, em vez do ícone padrão do NSIS.

### 2.1.1 — revisão da arquitetura

Nenhuma mudança de funcionamento; a primeira versão publicada da 2.1.
- A descrição da arquitetura foi atualizada onde não batia mais com o app:
  os servidores de pareamento levam, além do pareamento, as mensagens
  pequenas da transmissão (pausa, lista de espectadores e fotos de perfil).
  Vídeo e som continuam indo direto de um PC ao outro.
- Novo teste manual (`photo_sized_messages_pass_every_broker`, em
  `relay.rs`) que confere, nos servidores públicos de verdade, que
  mensagens do tamanho de uma foto chegam sem derrubar a conexão.

### 2.1.2 — tela mais limpa

- **Versão do app** aparece embaixo do nome, no topo da janela, pequena e
  em cor apagada.
- **Transmissão ao vivo:** os quadros de informação mostram só FPS e taxa.
  Resolução e codificador saíram (a resolução escolhida continua nos botões
  logo acima).
- **Player:** saiu a escolha entre "Fluidez" e "Baixo atraso", que era
  difícil de usar em tela cheia. O player fica sempre em "Fluidez" (~150 ms
  de buffer, imagem sem engasgos).

### Foto de perfil

- **Foto ao lado do nome**, no topo da janela (sem o texto "Seu nome" ao
  lado do campo). Ao clicar nela, dá para escolher uma imagem e
  **enquadrar**: arrastar para posicionar e aproximar pela barra ou pela
  rodinha do mouse. O círculo mostrado é exatamente o que os outros vão ver.
  Sem foto, aparecem as iniciais do nome numa cor própria.
- **Qualidade:** a foto é salva em 256×256 pixels, em JPEG com qualidade de
  92 %. Só baixa (até no mínimo 75 %, nunca menos) se a imagem for muito
  detalhada, para a mensagem de pareamento continuar pequena.
- **Onde fica:** na pasta `perfil` dentro da pasta onde o app foi instalado.
  As atualizações mantêm a foto; desinstalar o app apaga. Se essa pasta não
  puder ser gravada (instalação para todos os usuários), vai para a pasta de
  dados do app.
- **Quem transmite** vê a foto de cada espectador na lista "pessoas
  assistindo".
- **Quem assiste**, na aba "Assistir", vê embaixo do código o quadro
  **"Assistindo a:"**, com a foto e o nome de quem transmite, e o quadro
  **"Espectadores:"**, com a foto e o nome de todo mundo que está
  assistindo (o próprio aparece com "(você)"). O código continua visível ao
  lado do vídeo.
- As fotos vão pelo mesmo canal criptografado do código, uma vez para cada
  pessoa; se alguma se perder no caminho, o app pede de novo. Fotos
  recebidas que não forem uma imagem JPEG pequena são ignoradas (aparecem
  as iniciais).

### Tutorial

- O passo "Para mostrar a sua tela" agora explica que dá para escolher a
  qualidade que o computador aguenta melhor (e escolher uma menor se a
  imagem travar).

### Aba "Transmitir" reorganizada

- **Só dois quadros:** "O que transmitir" e "Transmissão". O quadro
  "Qualidade" saiu; o som foi para "O que transmitir" e o aviso do firewall,
  quando aparece, fica dentro de "Transmissão".
- **"Uma janela"** (sem o "(jogo, player…)").
- **Lista de janelas limpa:** mostra só o que tem botão na barra de tarefas
  (o mesmo critério do Windows). Somem janelas sem tela, como
  "Experiência de Entrada do Windows", cópias invisíveis de "Configurações",
  o painel do Realtek e outros processos de fundo. Cada janela aparece só pelo
  nome, sem resolução nem nome do arquivo .exe.
- **Lista ao vivo:** sem campo de busca e sem botão de atualizar; janelas
  abertas ou fechadas aparecem e somem sozinhas (a cada 2 segundos), e a
  janela escolhida continua marcada. Uma janela minimizada também pode ser
  escolhida (veja "Transmissão pausada" abaixo).
- **"Transmissão pausada":** quando a janela transmitida é minimizada, quem
  assiste vê a última imagem escurecida com o aviso "Transmissão pausada" e a
  explicação de que a imagem volta sozinha quando a janela for aberta. Ao
  abrir a janela de novo, o vídeo volta na hora. Quem transmite vê o status
  "Pausada: a janela está minimizada". O app confere a janela a cada 0,3 s e
  manda o aviso pelo mesmo canal criptografado do código, repetido a cada
  poucos segundos para ninguém ficar preso na pausa. O som continua, se o
  programa continuar tocando. Se a janela já estiver minimizada quando alguém
  conecta, a captura espera ela ser aberta.
- **Qualidade à escolha, sempre visível em "Transmissão"** (também durante a
  transmissão, com "Aplicar alterações"): 360p, 480p, 720p ou 1080p e 15, 30,
  60 ou 120 fps. O padrão continua 1080p a 60 fps. Embaixo aparece a taxa
  máxima estimada e, se o monitor for mais lento que os fps escolhidos, um
  aviso ("Seu monitor vai até 60 Hz…"). A escolha fica salva.
- **Som só da janela escolhida:** com "Uma janela" e o som ligado, vai só o
  som daquele programa (e dos processos filhos dele, como o processo de áudio
  dos navegadores). Discord, música em outro app e sons de aviso ficam de
  fora. Usa a captura por processo do Windows (Windows 10 versão 2004 ou mais
  novo); se o Windows não permitir, a transmissão continua sem som e avisa,
  em vez de mandar o som do computador inteiro. Com "Tela inteira" nada muda:
  vai tudo que toca na saída de som escolhida.
- **Limite de espectadores:** caixa "Limitar espectadores". Marcada, mostra
  uma barra de 1 a 99 e uma caixa para digitar o número; desmarcada, não há
  limite e a barra some.

---


Daqui para baixo, o documento descreve a reformulação completa do app, a da
versão 1.0: o que é **novo**, o que **mudou** em relação a como era e o que foi
**removido**. No fim há uma seção sobre o banco de dados, que não foi usado, e
outra com limitações conhecidas. O que mudou depois está nas seções de versão
acima e vale por cima do que está aqui; em especial, a qualidade, que era fixa
em 1080p60 na 1.0, voltou a ser escolhida por quem transmite na 2.1.

---

## Resumo em poucas linhas

| Antes | Agora |
|---|---|
| Congelava e travava: o vídeo era decodificado pelo processador, convertido para JPEG quadro a quadro e mostrado numa imagem `<img>`, com uma fila sem limite que acumulava atraso. | Quem assiste usa o WebRTC nativo do navegador ou do WebView2: decodifica na placa de vídeo, tem buffer contra oscilação da rede, recupera perdas e sincroniza áudio e vídeo. |
| Para conectar era preciso passar **endereço IP + porta + código**. Só funcionava na mesma rede, com VPN ou com redirecionamento de portas. | Basta passar **um código de 8 caracteres** (letras e números). Funciona entre casas e redes diferentes, sem configurar nada. |
| Muitas opções de qualidade (144p a 4K; 15 a 120 fps ou ilimitado; taxa manual; "otimização extra" opcional). | Qualidade fixa: **1080p a 60 fps** com taxa automática de até ~19 Mbit/s, acima da transmissão de 60 fps do Discord. A taxa se adapta sozinha à internet de cada espectador. |
| Cada quadro capturado era copiado inteiro para a memória (8 MB por quadro em 1080p) e convertido pelo processador. | A placa de vídeo converte e reduz o quadro. Só o resultado, menor, vai para o codificador, e o codificador é configurado para transmissão ao vivo. |
| O tempo de cada quadro vinha da saída do codificador e oscilava ("travadinhas"); áudio e vídeo se afastavam aos poucos. | Áudio e vídeo recebem o horário de quando foram capturados, num relógio único. |

Números do código: 34 arquivos alterados, cerca de 2.000 linhas adicionadas e
6.300 removidas, além dos arquivos novos.

---

## 1. Totalmente novo

### 1.1 Pareamento pela internet só com o código

Arquivos: `src-tauri/src/relay.rs` (lado de quem transmite) e `src/js/relay.js`
(lado de quem assiste).

**O problema.** Quem transmite e quem assiste estão sempre em casas diferentes,
quase sempre atrás de roteadores ou de CGNAT da operadora. Nenhum dos dois
aceita conexões de fora. Por isso o modelo antigo, em que o app de quem
transmite abria um servidor e o outro se conectava no IP dele, não funcionava
na prática fora da mesma rede.

**Como funciona agora.**
1. Ao clicar em "Iniciar transmissão", o app sorteia um código de **8
   caracteres** entre números e letras maiúsculas. Ficam de fora 0/O e 1/I,
   que se confundem ao ditar ou ler. São 32 símbolos, o que dá cerca de 1,1
   trilhão de códigos possíveis. O campo aceita o código em minúsculas, com
   espaço ou hífen, ou colado no meio de uma mensagem.
2. Os dois lados se conectam *para fora* em **três servidores públicos e
   gratuitos** de mensagens (protocolo MQTT por WebSocket seguro): EMQX, HiveMQ
   e Mosquitto. Os dois PCs se encontram numa "sala" nesses servidores.
3. Cada mensagem vai pelos três servidores ao mesmo tempo, e as duplicadas são
   descartadas na chegada. Se um servidor cair ou ficar lento, nada muda.
4. Nessa sala trafega a conversa inicial, de poucos KB: a oferta e a
   resposta do WebRTC e os endereços de rede. Desde a 2.1, passam também
   algumas mensagens pequenas da transmissão: o aviso de pausa, a lista de
   espectadores e as fotos de perfil (cada foto vai uma vez para cada pessoa,
   com até ~90 KB). **Vídeo e áudio vão direto de um PC para o outro**, sem
   passar por servidor.

**Privacidade.** O nome da sala e uma chave AES-256-GCM são derivados do código
com PBKDF2-SHA256 (60.000 iterações). Toda mensagem é criptografada. Quem mais
usa esses servidores públicos não vê o código, os IPs nem o conteúdo, e sem o
código não consegue ler nem forjar mensagens.

**Detalhes do protocolo.**
- O espectador envia `join` a cada 2 s, até 6 vezes, até receber resposta.
  Isso cobre perdas, já que os servidores não guardam mensagens. Sem resposta,
  aparece "Transmissão não encontrada".
- Quem transmite responde `paired` com o próprio nome, e o espectador mostra
  "Assistindo Fulano".
- Ao parar, quem transmite envia `end` para todos, e quem assiste vê "A
  transmissão foi encerrada…".
- O limite de espectadores é aplicado aqui: acima dele o espectador recebe a
  mensagem de "número máximo".
- Desde a 2.1, `join` e `paired` levam também a foto de perfil, e quem
  transmite manda pela sala o estado de pausa (`state`, repetido enquanto
  pausado), a lista de espectadores (`viewers`, repetida a cada 5 s) e as
  fotos (`photo`). Quem assiste pede de novo uma foto que não chegou
  (`need_photo`).
- Mensagens que chegam fora de ordem por servidores diferentes são tratadas. Os
  candidatos de rede que chegam antes da oferta ficam guardados e são aplicados
  depois.
- A implementação de MQTT é mínima, feita à mão nos dois lados (conectar,
  inscrever, publicar e ping). Nenhuma biblioteca extra.

### 1.2 Novo pipeline de mídia (captura → codificação → envio)

Arquivo: `src-tauri/src/pipeline.rs`.

- **Uma única codificação para todos os espectadores.** Com 1 ou 10 pessoas
  assistindo, o vídeo é codificado uma vez só. Cada espectador só recebe os
  pacotes com o próprio cabeçalho.
- **Relógio único (`MediaClock`).** Cada quadro e cada trecho de áudio leva o
  horário em que foi capturado. Antes, o horário vinha do intervalo entre saídas
  do codificador, o que fazia o vídeo tocar irregular e dessincronizar do som.
- **"Caixa de correio" de um quadro só (`FrameSlot`).** Se o codificador estiver
  ocupado, o quadro novo *substitui* o que estava esperando. Antes, o canal
  descartava o quadro mais novo e guardava o velho. O atraso não acumula.
- A captura e a codificação só começam quando o primeiro espectador conecta e
  param 10 s depois que o último sai.
- Quadros de "manutenção" mantêm a conexão viva quando a tela está parada.

### 1.3 Conversão de imagem na placa de vídeo

Arquivo: `src-tauri/src/gpu.rs`.

Usa o *video processor* do Direct3D 11, o mesmo hardware que os players de
vídeo usam. Ele converte o quadro capturado para NV12 (o formato que os
codificadores de hardware usam) e reduz a resolução numa única passada na GPU.
Antes, cada quadro criava uma textura nova, copiava 8 MB (1080p) ou 33 MB (4K)
para a memória e convertia tudo num único núcleo do processador. Esse era o
teto real de FPS, e piorava justamente com jogos pesados abertos.

### 1.4 Codificador de vídeo para transmissão ao vivo

Arquivos: `src-tauri/src/video_encoder.rs` e `src-tauri/src/h264.rs`.

- Usa NVIDIA NVENC, AMD AMF, Intel QuickSync ou Media Foundation, pela ordem.
  Se nenhum funcionar, usa o codificador de processador **openh264** como
  último recurso. Antes não existia esse recurso: sem codificador de hardware,
  o app não transmitia.
- **Sem lookahead e sem B-frames.** A configuração antiga pedia 16 a 32 quadros
  de antecipação: até 1 s de atraso extra, e caro em GPUs integradas.
- **Quadro-chave sob demanda.** Quando o espectador perde pacotes ou acaba de
  entrar, ele pede um quadro completo e recebe na hora. Antes o pedido era
  ignorado e a imagem ficava borrada ou congelada até o próximo quadro-chave
  periódico.
- **Taxa alterada ao vivo**, sem reiniciar a transmissão.
- `h264.rs` garante que todo quadro-chave leve os parâmetros SPS/PPS, para que
  quem entra no meio consiga decodificar.
- Correção específica para Intel QuickSync: ele recusava a troca de taxa ao
  vivo quando o tamanho do buffer também mudava.

### 1.5 Controle da transmissão e envio por espectador

Arquivo: `src-tauri/src/broadcast.rs`. Substitui o antigo `session.rs`, de 1.600
linhas.

- Cada espectador tem a própria conexão WebRTC, com timeout de handshake de
  30 s e tolerância de 12 s quando a conexão oscila.
- **Controle de taxa por espectador (`RateController`).**
  - Começa em **10 Mbit/s**, valor seguro para quase qualquer internet
    doméstica.
  - Sobe 8% por segundo enquanto não houver perda e o stream estiver de fato
    usando a taxa. Chega aos ~19 Mbit/s em cerca de 8 s de movimento.
  - Com mais de 10% de perda, corta proporcionalmente.
  - Usa também a estimativa de banda enviada pelo navegador (REMB), mas só
    quando ela indica que a rede está saturando.
  - O codificador segue o espectador com a pior conexão.
- **Envio cadenciado (pacing).** Os pacotes de um quadro grande não saem todos
  de uma vez, porque isso causa perda no Wi-Fi e no roteador.
- Um espectador que fica para trás pula para o próximo quadro-chave em vez de
  acumular atraso.
- Durante a transmissão, a resolução do timer do Windows sobe para 1 ms, o que
  dá precisão ao cadenciamento e ao ritmo de captura.
- Estatísticas a cada segundo para a tela de quem transmite: resolução, FPS,
  taxa, codificador e, por espectador, perda, taxa e limite da rede.

### 1.6 Player de quem assiste

Arquivos: `src/js/player.js` e `src/player.css`.

Um único player é usado na aba "Assistir" do app e na página `viewer.html`.
- Usa o WebRTC do próprio navegador ou do WebView2: decodificação na GPU,
  buffer contra oscilação da rede, retransmissão de pacotes perdidos e
  sincronia de áudio e vídeo.
- **Dois modos.** "Fluidez" guarda ~150 ms de buffer e evita engasgos. "Baixo
  atraso" toca o mais imediato possível.
- Controles sobre o vídeo, que somem quando o mouse para: mudo, volume, modo,
  estatísticas e tela cheia.
- Atalhos: **F** tela cheia (Esc sai), **M** mudo, **↑/↓** volume,
  **S** estatísticas, duplo clique alterna tela cheia. Os atalhos funcionam
  mesmo com o foco no controle de volume.
- **Tela cheia de verdade no app.** Dentro do WebView2, a tela cheia do HTML
  só preenchia a janela, com barra de título e bordas. Agora o app também
  coloca a própria janela em tela cheia (comando `set_window_fullscreen`) e
  volta ao normal ao sair. Se a transmissão acabar em tela cheia, ela fecha
  sozinha.
- Sem vídeo, os controles do player ficam ocultos. Em telas estreitas, como
  celular na página de navegador, os controles ficam compactos e o volume
  fica por conta dos botões do aparelho.
- No modo "teatro", o player ocupa o maior espaço 16:9 que cabe na janela,
  em qualquer tamanho e sem barra de rolagem.
- Painel de estatísticas: resolução, FPS, taxa, perda, buffer, latência,
  quadros perdidos, congelamentos, decodificador e tipo de conexão.
- **Reconexão automática** com intervalos crescentes, até 20 tentativas.
- Se o navegador bloquear o som automático, o vídeo começa mudo e aparece o
  botão "Clique para ativar o som".
- Proteção contra eco: se o mesmo PC estiver transmitindo o próprio som, o
  player começa mudo. Sem isso, o som tocado seria capturado de novo, o que
  gera loop e distorção.

### 1.7 Página para assistir pelo navegador

Arquivo: `src/viewer.html`.

Página independente com nome, código e o player. Ela precisa ser aberta por
**https**, porque a criptografia do navegador só funciona em página segura.
Para isso, a página precisaria ser hospedada, por exemplo no GitHub Pages; ver
"Limitações". Dentro do app, a aba "Assistir" já faz a mesma coisa.

### 1.8 Ajudas de rede automáticas

Arquivo: `src-tauri/src/net.rs`.

- **IPv6.** Os endereços IPv6 globais do PC entram na negociação de conexão.
  Muitas conexões residenciais no Brasil têm IPv6 nativo, e dois PCs com IPv6
  se alcançam direto, sem NAT no caminho.
- **UPnP.** O app pede ao roteador que abra as portas UDP 9900 a 9909 (uma por
  espectador). Isso garante a conexão mesmo quando a rede de quem assiste é
  restrita. As portas são fechadas de novo quando a transmissão termina.
- **Firewall do Windows.**
  - O instalador cria a regra de entrada do app e o desinstalador a remove.
  - Se a regra não existir, a tela mostra um cartão "Liberar no firewall", que
    pede permissão de administrador uma única vez.
- Detecção de **CGNAT** (IP compartilhado da operadora), com aviso explicando
  o que fazer se alguém não conseguir conectar.
- O WebView2 do app foi configurado para não esconder os endereços locais atrás
  de nomes mDNS, o que facilita a conexão direta.

### 1.9 Outras novidades

- **Logo novo ("Fluidez")**: um "play" com rastro de velocidade, em ciano e
  anil sobre grafite, que lembra os 60 fps. Substitui o ícone padrão do
  Tauri no instalador, na janela, na barra de tarefas e na bandeja, e aparece
  no cabeçalho do app e na página `viewer.html`. A fonte vetorial fica em
  `src-tauri/icons/icon-source.svg` (os PNG/ICO saem dela com `npx tauri icon`).
- **Mini tutorial "Como usar"** (`src/js/tutorial.js`). Abre sozinho na
  primeira vez que o app é aberto depois de instalado: 5 dicas curtas, em
  linguagem simples, sobre transmitir, assistir, tela cheia e som, e o que
  fazer se não conectar. A última dica avisa que dá para ver tudo de novo
  pelo botão "Ajuda", no topo da janela.
- **Nome do usuário** ("Seu nome", em `src/js/name.js`). Quem transmite vê quem
  está assistindo e quem assiste vê de quem é a transmissão. O padrão é o nome
  do computador.
- **Recuperar a tela após recarregar.** Se a interface recarregar (F5 ou
  recuperação do WebView2), a transmissão continua no backend. A aba
  "Transmitir" volta mostrando o código, o estado da internet e o botão de
  parar. O "Máximo de espectadores" fica salvo.
- **Notificações do Windows** quando alguém entra ou sai, em avisos e quando a
  transmissão termina. Servem para quando o app está minimizado na bandeja.
- **Instância única.** Abrir o app de novo só traz a janela existente para a
  frente.
- **Prioridade alta** para as threads de captura e codificação, sempre ativa.
  Um jogo pesado não "rouba" o processador da transmissão.
- **Testes automáticos**: 20 rápidos e 6 manuais com hardware e rede reais,
  incluindo um teste de pareamento pelos servidores públicos e um de
  transmissão ponta a ponta.

---

## 2. O que mudou de como era

| Arquivo | Como era | Como ficou |
|---|---|---|
| `src-tauri/src/capture.rs` | Cópia completa de cada quadro para a memória (com textura nova a cada quadro); canal que descartava o quadro mais novo. | Conversão na GPU (`gpu.rs`) e caixa de correio de 1 quadro, que sempre entrega o mais recente. |
| `src-tauri/src/audio_capture.rs` | Quando nada tocava, o Windows não entregava áudio. O fluxo parava e às vezes não voltava ("o áudio funcionou uma vez só"). | Preenche com silêncio quando não chega nada e numera as amostras pelo relógio, mantendo o som contínuo e sincronizado. |
| `src-tauri/src/audio_codec.rs` | Codificava e decodificava Opus (a decodificação acontecia no app de quem assistia). | Só codifica. Quem assiste decodifica no WebRTC nativo. |
| `src-tauri/src/rtc.rs` | H.264 Baseline. Pedidos de quadro-chave do espectador ignorados. Sem retransmissão. | H.264 **High** (melhor qualidade por bit), com Baseline de reserva. Retransmissão (NACK), pedidos de quadro-chave (PLI/FIR) e estimativa de banda (REMB). Opus estéreo com correção de erro (FEC). Fallback automático de portas e de mDNS. |
| `src-tauri/src/quality.rs` | Muitas combinações de resolução, FPS e taxa; tabela de taxas de até 24 Mbit/s em 1080p e 100 Mbit/s em 4K, independente do FPS. | **Fixo em 1080p60** (nunca aumenta telas menores), com prioridade alta. Taxa automática por bits por pixel: ~19 Mbit/s em 1080p60. |
| `src-tauri/src/lib.rs` | Comandos para sessão, preview de vídeo e preview de áudio. | Comandos enxutos: listar fontes e dispositivos de áudio, iniciar, aplicar, parar, consultar a transmissão em andamento, tela cheia da janela e firewall. A bandeja e o indicador "ao vivo" foram mantidos. |
| `src-tauri/tauri.conf.json` | Janela 800×600. | Janela 1180×780 (mínimo 900×620), centralizada. Argumentos do WebView2 para WebRTC (sem ocultar IPs locais, autoplay de áudio). |
| `src-tauri/nsis-hooks.nsh` | Só o Visual C++ Redistributable. | Também cria a regra do Firewall na instalação e a remove na desinstalação. |
| `src-tauri/Cargo.toml` | — | Novas dependências: `aes-gcm`, `pbkdf2`, `sha2` (criptografia do pareamento), TLS nativo do Windows no `tokio-tungstenite`, `igd-next` (UPnP), `tauri-plugin-single-instance` e mais recursos do crate `windows` (Direct3D 11, timer, Shell). |
| `src/index.html`, `src/styles.css` | Aba "Transmitir" com predefinições e ajustes avançados de qualidade, endereço e código. Aba "Assistir" com campos de servidor e código. | **Transmitir:** escolher a fonte, uma faixa fixa "1080p · 60 fps · até ~19 Mbit/s", o som do computador, o máximo de espectadores e o **código grande** com "Copiar código". Mostra estatísticas ao vivo, a lista de quem assiste e o estado da internet. **Assistir:** um campo para o código e o player em modo "teatro". |
| `src/js/broadcast.js` | Endereços, código, contagem de espectadores. | Código, estado da internet (UPnP/CGNAT), estatísticas, lista de espectadores com qualidade da conexão, firewall e "Aplicar alterações". |
| `src/js/quality.js` | Predefinições e opções avançadas. | Só o som: liga/desliga e escolha do dispositivo. |
| `src/js/watch.js` | Campos de servidor e código; player antigo. | Campo de código, que aceita "k7pm3qxd", "K7PM 3QXD", "K7PM-3QXD" ou texto colado com o código no meio. Usa o player novo. |
| `src/js/source-picker.js` | Lista de janelas por título. | Janelas identificadas pelo identificador do Windows (não confunde janelas com o mesmo nome), com busca e botão de atualizar. |
| `src/js/tabs.js`, `tauri.js`, `main.js` | — | Ajustes: lembra a última aba aberta; funciona fora do app (para a página de navegador); inicialização dos módulos novos. |
| "Aplicar alterações" | Existia. | Continua existindo, e agora só reinicia a parte que mudou (por exemplo, só o áudio). Ninguém precisa reconectar. |

---

## 3. O que foi removido

| Removido | Por quê |
|---|---|
| `src-tauri/src/session.rs` (1.611 linhas) | Substituído por `broadcast.rs` + `pipeline.rs`, com outra arquitetura: codificação única, relógio único, controle de taxa por espectador. |
| `src-tauri/src/video_preview.rs` | Decodificava o vídeo no processador, reconvertia cada quadro para JPEG e servia por HTTP local para uma `<img>`. Era a principal causa dos congelamentos e da pixelização. Foi substituído pelo WebRTC nativo do WebView2. |
| `src-tauri/src/audio_preview.rs`, `src/js/audio-playback.js`, `src/pcm-player-worklet.js` | Tocavam o áudio por um caminho próprio, sem sincronia com o vídeo. O WebRTC nativo faz isso. |
| `src-tauri/src/encoding.rs`, `src-tauri/src/hw_encoding.rs` | Substituídos por `video_encoder.rs`, com configuração para transmissão ao vivo e fallback por software. |
| `src-tauri/src/signaling_client.rs` e a pasta `signaling-server/` inteira | O servidor de sinalização embutido exigia que quem assiste alcançasse o IP e a porta de quem transmite, o que não funciona entre casas diferentes. Foi substituído pelo pareamento pelos servidores públicos criptografados (`relay.rs`). |
| Campo de **endereço/IP/porta** e o link `http://IP:9876/#código` | Agora basta o código. |
| **Predefinições e ajustes avançados de qualidade** (resolução de 144p a 4K, FPS de 15 a 144 ou ilimitado, taxa manual, interruptor de "otimização extra") | Pedido explícito: menos opções e sempre qualidade. A transmissão é sempre 1080p60 com taxa automática, e a prioridade alta fica sempre ligada. |
| `src/assets/javascript.svg`, `src/assets/tauri.svg` | Restos do modelo inicial do Tauri, sem uso. |

> Observação: durante o trabalho chegou a existir uma descoberta automática de
> transmissões na rede local e um servidor web embutido. Os dois foram
> descartados quando ficou definido que quem transmite e quem assiste estão
> sempre em redes diferentes. Não fazem parte do resultado final.

---

## 4. Por que não há banco de dados

Foi avaliado e **não é necessário**:
- O app não guarda nada que precise sobreviver entre computadores: não tem
  contas, histórico nem amigos. As preferências locais (nome, som, volume,
  modo do player, última aba, último código, máximo de espectadores) ficam no armazenamento local do
  próprio app.
- O que um servidor próprio resolveria é o **encontro dos dois PCs pela
  internet**. Isso foi resolvido sem custo e sem servidor para manter, com os
  servidores públicos de mensagens e criptografia de ponta a ponta.
- Um banco ou servidor próprio traria custo mensal, manutenção, um ponto único
  de falha e responsabilidade por dados de usuários, sem melhorar a qualidade
  nem a fluidez.

Se no futuro surgirem contas, lista de amigos ou "transmissões ao vivo agora",
aí sim valeria um backend com banco (por exemplo Supabase ou Firebase).

---

## 5. Limitações conhecidas e próximos passos sugeridos

- **Redes muito restritas.** Na grande maioria dos casos a conexão direta
  funciona: STUN e "hole punching", IPv6 e UPnP. A exceção é quando os *dois*
  lados estão em redes muito restritas, como CGNAT simétrico, redes
  corporativas ou de faculdade. Aí só um servidor TURN, que retransmite o
  vídeo, resolve. Ele tem custo de banda, porque o vídeo passa por ele. Hoje a
  saída é usar uma VPN gratuita (Radmin VPN, ZeroTier ou Tailscale) nos dois
  PCs: o app usa a VPN sozinho, sem configuração. Adicionar um TURN é um
  próximo passo possível.
- **Servidores públicos de pareamento.** Eles são gratuitos e sem garantia.
  Por isso são três ao mesmo tempo, e basta um funcionar. Se algum dia os três
  saírem do ar, a lista fica em `relay.rs` e `relay.js` e pode ser trocada por
  outros ou por um servidor próprio.
- **Assistir pelo navegador sem instalar.** A página `viewer.html` está pronta,
  mas precisa ser publicada em https (por exemplo, no GitHub Pages) para
  funcionar fora do app.
- **Teste real entre duas casas.** O pareamento foi testado pelos servidores
  públicos reais, e a transmissão de ponta a ponta foi testada neste PC (Intel
  Iris Xe, QuickSync, 1080p). Falta o teste com duas conexões de internet
  diferentes.
- **Tela parada.** Com a tela parada, o painel do player pode mostrar FPS baixo
  e "congelamentos". É esperado: não há quadros novos para enviar, e o contador
  do navegador interpreta a pausa como congelamento.
- **Testar no mesmo PC com som.** Transmitir e assistir com som ligado no mesmo
  computador gera eco: o som tocado é capturado de novo. O player já começa
  mudo nesse caso, e o teste manual automático transmite sem som por padrão.
