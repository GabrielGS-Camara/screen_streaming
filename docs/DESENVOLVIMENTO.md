# Screen Sharing — parte técnica

Como o app funciona por dentro, como compilar e testar, e como lançar uma
versão nova. O guia de uso para quem só vai usar o app está no
[README](../README.md); o histórico do que mudou em cada versão está em
[MUDANCAS.md](MUDANCAS.md).

## Detalhes que ficaram fora do guia de uso

- **Requisitos para transmitir:** de preferência uma GPU com encoder H.264
  (NVIDIA NVENC, AMD AMF, Intel QuickSync ou o do próprio Windows), o que
  cobre praticamente qualquer PC Windows 10/11 recente, mesmo sem placa de
  vídeo dedicada. Sem isso, o app usa um codificador por software (mais
  pesado para o processador).
- **Som só da janela** (WASAPI por processo) precisa do Windows 10 versão
  2004 ou mais novo. O som é Opus estéreo.
- **Taxa de vídeo:** automática (1080p60: até ~19 Mbit/s) e se adapta à
  internet de cada espectador.
- **Foto de perfil:** fica em `perfil\foto.jpg`, dentro da pasta onde o app
  foi instalado.
- **O instalador já traz tudo o que o app precisa:**
  - As **DLLs do FFmpeg** (encoding por hardware) vêm dentro do instalador.
  - O **Opus** (áudio) é compilado dentro do executável.
  - O **Visual C++ Redistributable** é instalado nos bastidores, só se a
    máquina ainda não tiver um.
  - O **WebView2 Runtime** (motor da interface) já vem no Windows 11; no
    Windows 10 sem ele, o instalador baixa e instala.
- **Antivírus:** se o app não abrir reclamando de DLL faltando, o motivo
  mais comum é o antivírus removendo por engano um arquivo de codec (falso
  positivo conhecido com nomes como "avcodec").
- **SmartScreen:** o aviso "O Windows protegeu o computador" aparece porque o
  instalador não tem assinatura Authenticode. A assinatura das
  atualizações (abaixo) é outra coisa.
- **Redes restritas:** CGNAT de operadora dos dois lados ou rede corporativa
  podem impedir a conexão direta; uma VPN (Radmin VPN, ZeroTier, Tailscale)
  resolve.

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
  três servidores MQTT públicos ao mesmo tempo. Por eles passam também as
  mensagens pequenas da transmissão (pausa, lista de espectadores e fotos de
  perfil); vídeo e som nunca. Detalhes em `src-tauri/src/relay.rs`.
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

Build do instalador (Windows, NSIS): `npm run build` — gera o instalador
assinado em `src-tauri/target/release/bundle/nsis/`. Precisa da chave de
assinatura (ver abaixo).

## Lançar uma versão (atualização automática)

Os apps instalados consultam
`releases/latest/download/latest.json` deste repositório e se atualizam a
partir dele (plugin updater do Tauri; configuração em
`plugins.updater` no `tauri.conf.json`).

1. Mude a versão em `package.json`, `package-lock.json`,
   `src-tauri/tauri.conf.json` e `src-tauri/Cargo.toml`; faça o commit e o
   push na `main`.
2. Rode `npm run release -- "O que mudou nesta versão"`. O script
   (`scripts/release.mjs`) gera o instalador assinado e cria o Release
   `v<versão>` no GitHub com `Screen-Sharing-Setup.exe` e `latest.json`.
   Precisa do `gh` com login feito.

**Chave de assinatura:** fica fora do repositório, em
`%USERPROFILE%\.tauri\screen-sharing.key` (ou no caminho de
`TAURI_SIGNING_PRIVATE_KEY_PATH`). Os apps só instalam atualizações
assinadas com ela. **Guarde uma cópia de segurança**: se ela se perder, quem
já tem o app precisa baixar e instalar a próxima versão manualmente.

O `identifier` (`com.gabrielcamara.screenstreaming`) continua o do nome
antigo de propósito: é ele que mantém as configurações dos usuários e o
vínculo das atualizações. Não mude.
