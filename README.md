<p align="center"><img src="docs/images/xiby/visao-geral.jpg" width="100%" alt="O Xiby Smooth: a faixa no topo da tela, com música, apps, memória, processador, temperaturas, clima e relógio; abaixo, o painel inicial com o Spotify tocando e o painel das temperaturas"></p>
<h1 align="center">Xiby Smooth</h1>
<p align="center">A minha versão do <a href="https://github.com/fursonek/smooth">Smooth</a>, do <a href="https://github.com/fursonek">fursonek</a>, com algumas mudanças para o meu uso.</p>

O [Smooth](https://github.com/fursonek/smooth), do [fursonek](https://github.com/fursonek), substitui a barra de tarefas,
o menu Iniciar, o Alt+Tab e as configurações rápidas do Windows 11. É um programa só, nativo, escrito em Rust.

Esta é a versão que eu uso no dia a dia: o Smooth com uma faixa no topo da tela, pensada para um monitor ultrawide, e com o que
eu usava no [Xiby Shield](https://github.com/schiminsky/xiby-shield), meu painel antigo: temperaturas, RGB dos periféricos,
macros e Spotify. As mudanças foram feitas para o meu computador e para o meu jeito de usar.
**Se alguém quiser usar, fique à vontade.**

> Baseado no Smooth **0.6.0**. Tudo o que o Smooth faz continua aqui; para conhecer o programa em si, leia o
> [README do Smooth](https://github.com/fursonek/smooth#readme).

## O que muda em relação ao Smooth

### Uma faixa de ponta a ponta

<img src="docs/images/xiby/faixa-esquerda.png" width="31%" alt="O escudo e a música tocando"> <img src="docs/images/xiby/faixa-centro.png" width="31%" alt="Os apps no centro da faixa"> <img src="docs/images/xiby/faixa-direita.png" width="36%" alt="Memória, processador, temperaturas, clima e relógio">

- Em vez das ilhas flutuantes, uma faixa só, de uma borda à outra, como a barra do macOS.
- O logo à esquerda é editável: qualquer ícone das [Nerd Fonts](https://www.nerdfonts.com/cheat-sheet) pelo código
  (como `f18bf`), o próprio ícone colado ou uma imagem. *Configurações › Aparência › Logo da faixa.*
- Os apps e o Iniciar ficam no centro da tela; passar o mouse aumenta o ícone um pouco, sem pular.
- Os números da barra têm largura fixa: 99% e 100% ocupam o mesmo espaço, e nada fica dançando.
- Cada parte do relógio e do status (clima, Wi-Fi e som, data) pode ser ligada e desligada.

<img src="docs/images/xiby/aparencia.png" width="560" alt="Configurações › Aparência, com o botão que abre os ícones das Nerd Fonts e o campo do logo da faixa">

### Temperaturas

<img src="docs/images/xiby/temperaturas.png" width="360" alt="O painel das temperaturas: processador e placa de vídeo lado a lado, o calor de cada núcleo, a memória de vídeo, os clocks e o limite de consumo">

Uma ilha com as temperaturas do processador e da placa de vídeo; com um clique, o painel completo: núcleo mais quente,
uso e consumo, o calor de cada núcleo, ventoinha, memória de vídeo, clocks e limite de consumo.

- **Processador:** lido por um ajudante pequeno, `smooth-hardware.exe`, o único que roda como administrador. Ele usa o
  driver [PawnIO](https://pawnio.eu) e só funciona com processadores **Intel**. Instala em *Configurações › Barra › Temperaturas*.
- **Placa de vídeo:** lida pelo driver da **NVIDIA**, sem administrador.

### Periféricos

<img src="docs/images/xiby/dispositivos-iluminacao.png" width="49%" alt="A página Dispositivos: efeito e cor de cada peça com iluminação"> <img src="docs/images/xiby/dispositivos-mouse-macros.png" width="49%" alt="DPI e taxa de atualização do mouse, modo jogo e macros">

Uma página *Dispositivos* nas configurações, direto no hardware, sem OpenRGB nem o Synapse:

- **Iluminação:** efeito, cor, brilho e velocidade de cada peça. Só aparece o que foi encontrado.
  - memórias com chip ENE (como as XPG e as ASUS Aura), pelo ajudante;
  - placas de vídeo com chip ENE (como a ASUS TUF RTX 3050), pela NvAPI;
  - teclados e mouses Razer (testado com o Cynosa Chroma V2 e o DeathAdder Essential V2).
- **Mouse:** sensibilidade (DPI) e taxa de atualização.
- **Modo jogo:** a tecla Windows para de funcionar e a luz de jogo do teclado acende.
- **Macros:** um atalho que digita um texto, com teclas entre chaves: `{enter}`, `{ctrl+c}`, `{wait 300}`…

### Spotify

<img src="docs/images/xiby/spotify-biblioteca.png" width="560" alt="A biblioteca do Spotify: à esquerda a música tocando, com capa, tempo, controles, volume e o que vem a seguir; à direita os álbuns em capas do mesmo tamanho">

O Smooth vira um aparelho do Spotify Connect (feito com o [librespot](https://github.com/librespot-org/librespot)), que toca
sem o app do Spotify aberto. No Spotify ele aparece com o nome do computador, como o app oficial. Precisa do Spotify **Premium**.

- **Na faixa:** o fone ao lado do escudo abre a biblioteca; quando uma música toca pelo Smooth, a pílula dela entra no lugar do fone.
- **A biblioteca:** à esquerda, o que toca (capa, tempo, aleatório, voltar, tocar, avançar, repetir, volume) e o que vem a seguir;
  à direita, as playlists e os álbuns em capas do mesmo tamanho e a busca.
- **Páginas de playlist, álbum e artista,** com uma faixa na cor da capa: tocar, tocar em ordem aleatória, a rádio do artista,
  as mais tocadas, a discografia e mais do mesmo artista.
- **Botão direito** em qualquer música ou capa: tocar agora, adicionar à fila, ir para a rádio da música, ir para o artista ou
  para o álbum, copiar o link e abrir no navegador.
- **Conta no seu histórico.** O librespot toca sem avisar o Spotify, então nada entrava em *Tocadas recentemente*, nas
  estatísticas nem na Retrospectiva. O Smooth manda, a cada música, o mesmo aviso que o app de computador manda (o caminho
  descoberto em [librespot#1759](https://github.com/librespot-org/librespot/pull/1759)), com o tempo que ela tocou de verdade.
  Se o Smooth fechar ou o PC dormir no meio de uma música, ela é enviada na próxima vez. É um caminho que a Spotify não
  documenta: se ela mudar alguma coisa, o player continua tocando, só o aviso para.

### Dois players ao mesmo tempo

Música e vídeo juntos (o Spotify baixinho e um vídeo no navegador) ficam cada um com a sua pílula, a sua capa e a sua onda
de som, que se mexe só com o som daquele app. A roda do mouse em cima de cada um muda o volume dele. Um clique abre o
cartão do player, com os controles e o volume do app; o do Spotify abre a biblioteca.

### Netflix e outros serviços no navegador

A Netflix no navegador não diz ao Windows o que está passando, só "Netflix". A extensão em
[`extras/streaming-midia`](extras/streaming-midia) lê na página o episódio e a série e busca a capa pelo nome (no
[TVmaze](https://www.tvmaze.com) e na Wikipédia): na faixa aparece "E2 · Beater", *Sword Art Online*, com a capa. Também cobre
Prime Video, Disney+, Max, Crunchyroll, Globoplay, Paramount+, Apple TV+ e MUBI quando eles não informam nada. Para instalar no
Edge ou no Chrome, veja o [LEIAME](extras/streaming-midia/LEIAME.md).

### Notificações

Duas formas, em *Configurações › Notificações › Onde aparecem*:

- **Compacto:** tudo dentro da faixa, como uma pílula curta depois do que está tocando, que some sozinha.
- **Estendido:** fora da faixa. A notificação de um app aberto (Discord, Claude…) sai de baixo do ícone dele; a do Windows e a
  do próprio Smooth (um print, o Windows Defender) descem do escudo.

Em nenhuma das duas a notificação toma o lugar da música ou da agenda. E com *Esconder os balões do Windows*, os balões do
canto da tela somem enquanto o Smooth está aberto: as notificações continuam na central do Windows, e os balões voltam quando o
Smooth fecha.

### Volume por app

A roda do mouse em cima do ícone de um app muda só o volume dele. Em cima da pílula, com música tocando, muda o volume do player.

### Outros

- Tradução das partes novas para os 15 idiomas do Smooth.
- O escudo abre o painel inicial (foco, guardados, calendário); a música saiu de lá e ficou na própria faixa.
- A lista dos programas que mais usam memória mostra a memória que eles ocupam de verdade, como o Gerenciador de Tarefas,
  e não a que reservaram.
- Na primeira vez, as cores, os efeitos e as macros do Xiby Shield são trazidos de lá, e o login do Spotify também.

## Para usar

Não há versão pronta para baixar: é preciso compilar. Instale o [Rust](https://rustup.rs) e as ferramentas de build C++ do
Visual Studio, e rode:

```
cargo build --release
target\release\smooth.exe --try      ao lado da barra do Windows, sem pegar nenhuma tecla
target\release\smooth.exe            para valer
```

As configurações ficam em `%LOCALAPPDATA%\Smooth`, como no Smooth.

As atualizações de dentro do programa vêm dos [releases deste repositório](https://github.com/schiminsky/xiby-smooth/releases),
não do Smooth original: uma versão nova do Smooth chega aqui quando eu a trago para cá.

Algumas partes dependem do meu hardware: as temperaturas do processador precisam de um Intel, as da placa de vídeo e o
RGB dela, de uma NVIDIA; os periféricos são os que eu tenho. O resto é o Smooth de sempre.

## Licença

Como o Smooth, o programa é software livre sob a [GNU GPL, versão 3](LICENSE); `motion`, `shapes` e `compose` podem ser
usados em qualquer coisa, sob MIT ou Apache 2.0.

- As partes que vieram do [Xiby Shield](https://github.com/schiminsky/xiby-shield) (temperaturas, RGB, macros, Spotify) são do
  mesmo autor e, como ele, estão sob a GPL 3. A extensão de `extras/streaming-midia` também.
- Os módulos do PawnIO em [`crates/hardware/modules`](crates/hardware/modules) são do projeto PawnIO, sob a LGPL 2.1.
- O librespot é MIT. Os dados do clima são do [Open-Meteo](https://open-meteo.com), CC BY 4.0.

O Smooth foi criado pelo [fursonek](https://github.com/fursonek), e o original está em
[fursonek/smooth](https://github.com/fursonek/smooth). Esta versão não tem ligação oficial com ele. Não é afiliado à Microsoft,
à Spotify, à Netflix, à Razer, à NVIDIA nem à ASUS.
