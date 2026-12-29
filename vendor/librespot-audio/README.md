# librespot-audio 0.8.0 (com uma mudança)

Cópia de [librespot-audio](https://crates.io/crates/librespot-audio) 0.8.0, do projeto
[librespot](https://github.com/librespot-org/librespot), licença MIT (ver o `Cargo.toml`).

A única mudança está em `src/fetch/mod.rs` e `src/fetch/receive.rs`: a música que está tocando fica
na memória (`NamedTempFile` virou um buffer em RAM) em vez de um arquivo temporário no disco. Assim o
Smooth não grava nada no disco enquanto toca música.

Usada pelo `[patch.crates-io]` do `Cargo.toml` da raiz.
