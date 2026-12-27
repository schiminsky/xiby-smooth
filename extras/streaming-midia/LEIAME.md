# Streaming no controle de mídia

Alguns serviços de streaming no navegador não contam ao Windows o que está passando, então o controle de
mídia (e o Xiby Smooth) só mostra o nome do site. Esta extensão preenche o título e a capa, como o YouTube
já faz sozinho.

- **Netflix:** episódio em cima ("E2 · Beater"), série embaixo, e a capa da série. Filme: nome do filme e o pôster.
- **Prime Video, Disney+, Max, Crunchyroll, Globoplay, Paramount+, Apple TV+ e MUBI:** só entra quando o
  próprio site não informa nada. O título sai do nome da página, e embaixo fica o nome do serviço.
  Testado só na Netflix até agora; nos outros, o resultado depende de como cada site nomeia a página.

A capa é buscada pelo nome da série ou do filme em catálogos abertos: [TVmaze](https://www.tvmaze.com/)
para séries, animes e documentários, e a Wikipédia para filmes (e o que o TVmaze não tiver). Só o nome vai
para eles.

## Instalar no Edge

1. Abra `edge://extensions`.
2. Ligue **Modo de desenvolvedor**.
3. **Carregar sem pacote** e escolha esta pasta (`extras/streaming-midia`).
4. Recarregue a aba do serviço.

Também funciona no Chrome (`chrome://extensions`).
