# Screen Sharing

> Até a versão 1.0.3 o app se chamava **Screen Streaming**.

Aplicativo para Windows que mostra a sua tela (ou uma janela só) para outras
pessoas pela internet. Foi feito para jogos, animes e filmes. Para alguém
assistir, basta passar um código de 8 letras e números.

## O que dá para fazer

- Mostrar a **tela inteira** ou **uma janela**. Se você minimizar a janela,
  quem assiste vê "Transmissão pausada" até ela voltar.
- Escolher a **qualidade**: de 360p a 1080p e de 15 a 120 quadros por segundo.
  O padrão é 1080p a 60 quadros por segundo.
- Mandar o **som** junto. Com "Uma janela", vai só o som daquela janela.
- Várias pessoas assistindo com o mesmo código, com **limite** opcional de 1
  a 99 pessoas.
- **Nome e foto de perfil**, que aparecem para quem transmite e para quem
  assiste.
- Funciona entre casas e redes diferentes, sem configurar nada.
- O app **se atualiza sozinho** quando sai uma versão nova.

## Instalação

Você precisa de Windows 10 ou 11 e de internet nos dois computadores.

1. Baixe o instalador:
   <https://github.com/GabrielGS-Camara/screen_streaming/releases/latest/download/Screen-Sharing-Setup.exe>
2. Abra o arquivo baixado. Se aparecer "O Windows protegeu o computador",
   clique em **Mais informações** e depois em **Executar assim mesmo**.
3. Pronto. Quem tinha o antigo "Screen Streaming" não precisa desinstalar
   nada: o instalador troca a versão antiga sozinho e mantém as
   configurações.

## Primeiro uso

- Escreva o seu nome no campo do topo da janela. É assim que os outros sabem
  quem você é.
- Para pôr uma foto, clique no círculo ao lado do nome, escolha uma imagem,
  arraste para posicionar, aproxime pela barra ou pela rodinha do mouse e
  clique em **Salvar foto**. O que aparece dentro do círculo é o que os
  outros vão ver.
- O botão **Ajuda** abre de novo o tutorial.

## Como usar

### Transmitir sua tela

1. Abra a aba **Transmitir**.
2. Escolha "Tela inteira" ou "Uma janela" (clique na janela, na lista).
3. Deixe "Transmitir o som" ligado se quiser enviar o som. Com "Uma janela",
   vai só o som dela (Discord, música etc. ficam de fora).
4. Em **Transmissão**, escolha a resolução e os quadros por segundo, se
   quiser mudar do padrão (1080p, 60 fps). Se a imagem travar para quem
   assiste, escolha uma qualidade menor.
5. Se quiser, marque **Limitar espectadores** e escolha o máximo (1 a 99).
6. Clique em **Iniciar transmissão** e passe o **código de 8 caracteres** que
   aparece para quem vai assistir (botão "Copiar código").
7. Pode trocar a fonte, a qualidade ou o som durante a transmissão e clicar
   em **Aplicar alterações**, sem que ninguém precise reconectar.
8. **Parar transmissão** encerra para todo mundo.

### Assistir a uma transmissão

1. Na aba **Assistir**, digite o código que recebeu (maiúsculas ou minúsculas,
   com ou sem espaço) e clique em **Assistir**.
2. Do lado do vídeo aparecem quem está transmitindo ("Assistindo a:") e quem
   mais está assistindo ("Espectadores:").
3. Atalhos: **F** tela cheia (Esc sai) · **M** mudo · **↑/↓** volume ·
   **S** estatísticas · duplo clique: tela cheia.
4. **Sair** encerra só a sua conexão.

### Atualizações

Quando sai uma versão nova, o app mostra "Nova versão disponível". Clique em
**Atualizar agora**: ele baixa, instala e abre de novo sozinho.

### Se algo der errado

- **Não conecta:** na primeira transmissão o Windows pode pedir permissão no
  Firewall. Permita, ou use o botão "Liberar no firewall" que o app mostra.
- **Continua sem conectar:** algumas redes (de certas operadoras de internet,
  de empresa ou de faculdade) bloqueiam a conexão direta. Instalem nos dois
  computadores uma VPN gratuita como **Radmin VPN**, **ZeroTier** ou
  **Tailscale**; o app usa ela sozinho.
- **Eco no som:** não transmita e assista com som no mesmo computador, porque o
  som tocado é capturado de novo. O app já começa mudo nesse caso.
- **O app não abre depois de instalado:** às vezes o antivírus apaga um
  arquivo do app por engano. Adicione uma exceção para a pasta do app e
  instale de novo.

## Mandar o app para outras pessoas

**1. O link para mandar.** É sempre este, e baixa sempre a versão mais nova,
então não precisa trocar quando sair outra:

<https://github.com/GabrielGS-Camara/screen_streaming/releases/latest/download/Screen-Sharing-Setup.exe>

**2. Para achar o link no GitHub:**

1. Abra <https://github.com/GabrielGS-Camara/screen_streaming>.
2. Na coluna da direita, clique em **Releases** (ou no selo **Latest**).
3. Em **Assets**, clique com o botão direito em **Screen-Sharing-Setup.exe**
   e escolha **Copiar endereço do link**.

Esse link aponta para aquela versão específica; o link do item 1 serve para
qualquer versão.

**3. O que mandar** (é só copiar e colar):

```text
Instala o Screen Sharing para a gente ver a tela um do outro:
https://github.com/GabrielGS-Camara/screen_streaming/releases/latest/download/Screen-Sharing-Setup.exe

1. Abre o arquivo baixado (Screen-Sharing-Setup.exe, uns 73 MB).
2. Se aparecer "O Windows protegeu o computador", clica em "Mais informações" e depois em "Executar assim mesmo".
3. Depois de instalado, coloca seu nome no topo da janela (e uma foto, se quiser, clicando no círculo ao lado).
4. Para assistir: vai na aba "Assistir", cola o código de 8 letras que eu te mandar e clica em "Assistir".
Novas versões chegam sozinhas, não precisa baixar de novo.
```

**4. Quem tem a versão antiga** (Screen Streaming 1.0.x) precisa instalar
pelo link uma vez, porque a versão antiga não sabe se atualizar. O instalador
remove a versão antiga sozinho e mantém as configurações.

**5. Daqui para frente:** quem já tem o app vê "Nova versão disponível" a
cada versão nova e atualiza com um clique. Não precisa mandar nada.
