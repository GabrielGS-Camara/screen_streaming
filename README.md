# Screen Streaming

Aplicativo Windows para transmitir a tela (ou uma janela específica) para
outras pessoas pela internet — feito para jogos, animes e filmes: 1080p a 60
fps, com o vídeo indo direto de um PC para o outro. Para conectar, basta um
código de 8 caracteres (letras e números).

> O que mudou na reformulação (novo / alterado / removido): veja
> [docs/MUDANCAS.md](docs/MUDANCAS.md).

## Funcionalidades

- Capturar a **tela inteira** ou **uma janela específica**.
- Qualidade fixa e alta: **1080p a 60 fps**, taxa automática (até ~19 Mbit/s)
  que se adapta sozinha à internet de cada espectador.
- **Som do computador** opcional (Opus estéreo).
- **Vários espectadores** com o mesmo código, com limite configurável e lista
  de quem está assistindo (com a qualidade da conexão de cada um).
- **Conexão só com o código**, de qualquer rede — sem IP, porta, servidor ou
  configuração de roteador.
- **Aplicar alterações** (fonte/som) sem derrubar quem está assistindo.
- Player com **tela cheia**, volume, modo "Fluidez"/"Baixo atraso",
  estatísticas e reconexão automática.

## Instalação

Requisitos para **usar** o app (não confundir com os pré-requisitos de
desenvolvimento mais abaixo, que só valem para quem for compilar o
código-fonte):

- Windows 10/11.
- Internet nos dois computadores.
- Para transmitir: de preferência uma GPU com encoder H.264 (NVIDIA NVENC,
  AMD AMF, Intel QuickSync ou o do próprio Windows) — praticamente qualquer PC
  Windows 10/11 recente, mesmo sem placa de vídeo dedicada. Sem isso, o app
  usa um codificador por software (mais pesado para o processador).

Passo a passo:

1. Baixe o instalador (`screen_streaming_<versão>_x64-setup.exe`) e rode-o.
2. O Windows SmartScreen pode avisar "O Windows protegeu o computador" por o
   instalador não ser assinado digitalmente — clique em "Mais informações" e
   depois "Executar assim mesmo".
3. Pronto — não é preciso instalar mais nada separadamente. O instalador já
   cuida de tudo que o app precisa em tempo de execução:
   - As **DLLs do FFmpeg** (encoding por hardware) vêm embutidas no próprio
     instalador.
   - O **Opus** (áudio) está compilado direto dentro do executável — nenhum
     arquivo separado.
   - O **Visual C++ Redistributable** é instalado automaticamente nos
     bastidores, mas só se a máquina ainda não tiver um (a maioria já tem).
   - O **WebView2 Runtime** (motor que desenha a interface) já vem no
     Windows 11; no Windows 10 sem ele, o próprio instalador baixa e instala
     — só precisa de internet nesse passo específico.
4. Se o app não abrir depois de instalado reclamando de alguma DLL faltando,
   o motivo mais comum é o antivírus removendo por engano um dos arquivos de
   codec (falso positivo conhecido com nomes como "avcodec") — adicione uma
   exceção para a pasta de instalação e instale de novo.

## Como usar

### Transmitir sua tela

1. Abra o app na aba **Transmitir**.
2. Escolha "Tela inteira" ou "Uma janela" (busque pelo nome na lista).
3. Deixe "Transmitir o som do computador" ligado se quiser enviar o som.
4. Se quiser, limite o **número máximo de espectadores**.
5. Clique em **Iniciar transmissão** e passe o **código de 8 caracteres** que
   aparece para quem vai assistir (botão "Copiar código").
6. A captura começa quando a primeira pessoa conecta. Pode trocar a fonte ou o
   som e clicar em **Aplicar alterações** sem que ninguém precise reconectar.
7. **Parar transmissão** encerra para todo mundo.

### Assistir a uma transmissão

1. Na aba **Assistir**, digite o código que recebeu (maiúsculas ou minúsculas,
   com ou sem espaço) e clique em **Assistir**.
2. Atalhos: **F** tela cheia (Esc sai) · **M** mudo · **↑/↓** volume ·
   **S** estatísticas · duplo clique: tela cheia.
3. **Sair** encerra só a sua conexão.

### Se não conectar

- Na primeira transmissão o Windows pode pedir permissão no Firewall —
  permita (ou use o botão "Liberar no firewall" que o app mostra).
- Em redes muito restritas dos dois lados (CGNAT de operadora, rede de
  empresa/faculdade), instalem nos dois computadores uma VPN gratuita como
  **Radmin VPN**, **ZeroTier** ou **Tailscale** — o app usa ela sozinho.
- Não transmita e assista com som no mesmo computador: o som tocado é
  capturado de novo (eco). O player já começa mudo nesse caso.

## Como funciona

- **Backend:** Rust (via [Tauri](https://tauri.app)). Captura com Windows
  Graphics Capture, conversão de imagem na GPU (Direct3D 11), H.264 por
  hardware (NVENC/AMF/QuickSync/Media Foundation, com openh264 de reserva),
  áudio do sistema por WASAPI + Opus.
- **Transporte:** WebRTC — o vídeo vai direto de um PC para o outro (STUN,
  IPv6, UPnP). Quem assiste usa o WebRTC nativo do WebView2 (decodificação na
  GPU, buffer anti-engasgo, recuperação de perdas).
- **Pareamento:** o código de 8 caracteres vira o nome de uma sala e uma chave de
  criptografia; os dois PCs trocam os dados de conexão (criptografados) por
  três servidores MQTT públicos ao mesmo tempo. Detalhes em
  `src-tauri/src/relay.rs`.
- **UI:** HTML/CSS/JS no WebView2.

## Desenvolvimento

Tudo nesta seção só é necessário para **compilar o código-fonte** — quem só
vai usar o app instala o `.exe` da seção "Instalação" acima e não precisa de
nada disso.

Pré-requisitos:

- [Rust](https://www.rust-lang.org/tools/install) (o instalador do `rustup`
  no Windows já oferece para instalar o linker/Build Tools da Visual Studio
  que o toolchain padrão precisa — aceite essa opção) e
  [Node.js](https://nodejs.org/).
- LLVM/libclang — necessário para o `bindgen` de algumas dependências
  nativas (ex: FFmpeg).
- As **DLLs do FFmpeg** (build LGPL "shared", mesma versão major usada em
  `src-tauri/Cargo.toml` — `ffmpeg-next = "9"`) — necessárias em tempo de
  execução para o encoder de hardware funcionar. Deixe-as em algum diretório
  no `PATH`, ou copie para `src-tauri/ffmpeg-bin/*.dll` (pasta gitignored,
  precisa criar manualmente — é também de onde `npm run build` empacota as
  DLLs no instalador).

Só necessário se for gerar o instalador (`npm run build`), não para
`npm run tauri dev`:

- O instalador oficial do **Visual C++ Redistributable x64**
  ([aka.ms/vs/17/release/vc_redist.x64.exe](https://aka.ms/vs/17/release/vc_redist.x64.exe))
  salvo em `src-tauri/vcredist/vc_redist.x64.exe` (pasta gitignored, mesma
  ideia da `ffmpeg-bin/`) — `npm run build` empacota esse arquivo no
  instalador, que passa a instalá-lo automaticamente em quem não tiver (ver
  `nsis-hooks.nsh`).

```bash
npm install
npm run tauri dev
```

Testes: `cargo test` (dentro de `src-tauri/`) roda os testes rápidos;
`cargo test -- --ignored --nocapture` roda os testes reais, que precisam de
tela/GPU/rede de verdade (entre eles, o pareamento pelos servidores públicos
e uma transmissão de ponta a ponta — `SS_E2E_SECS` define a duração,
`SS_E2E_AUDIO=1` liga o som).

Build do instalador (Windows, NSIS): `npm run build` (equivalente a
`npm run tauri build`) — gera o instalador em
`src-tauri/target/release/bundle/nsis/`.
