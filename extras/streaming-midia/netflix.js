// A Netflix não diz ao Windows o que está passando: só "Netflix". Este script lê o título na própria página
// e o entrega pela Media Session, como o YouTube faz: episódio em cima, série embaixo, e a capa.
(() => {
  const TAG = "[streaming-midia]";
  let id = null;      // o vídeo de agora, pelo endereço /watch/<id>
  let meta = null;    // { title, artist, album, art }
  let sure = false;   // veio da Netflix mesmo (e não só do texto na tela)
  let busy = false;

  const watching = () => (location.pathname.match(/^\/watch\/(\d+)/) || [])[1] || null;

  // A maior imagem de uma lista da Netflix.
  const biggest = (list) => {
    if (!Array.isArray(list) || !list.length) return null;
    const best = [...list].sort((a, b) => (b.w || b.width || 0) - (a.w || a.width || 0))[0];
    return best.url || best.src || null;
  };

  function fromVideo(v, want) {
    if (!v) return null;
    for (const s of v.seasons || []) {
      for (const e of s.episodes || []) {
        if (String(e.id ?? e.episodeId) === String(want)) {
          const ep = `T${s.seq}:E${e.seq}`;
          return {
            title: e.title ? `${ep} · ${e.title}` : ep,
            artist: v.title,
            album: "Netflix",
            art: biggest(e.stills) || biggest(e.thumbs) || biggest(v.boxart) || biggest(v.artwork),
          };
        }
      }
    }
    if (!v.title) return null;
    return {
      title: v.title,
      artist: v.type === "movie" && v.year ? `Filme · ${v.year}` : "Netflix",
      album: "Netflix",
      art: biggest(v.boxart) || biggest(v.artwork) || biggest(v.storyart),
    };
  }

  // O que o player da Netflix já carregou.
  function fromPlayer(want) {
    try {
      const m = window.netflix.appContext.state.playerApp.getState().videoPlayer.videoMetadata[want];
      const v = m && (m._video || (m.getVideo && m.getVideo()._video));
      return v ? fromVideo(v, want) : null;
    } catch {
      return null;
    }
  }

  // O mesmo pedido que o site faz para montar a tela do título.
  async function fromApi(want, build = window.netflix?.reactContext?.models?.serverDefs?.data?.BUILD_IDENTIFIER) {
    if (!build) return null;
    const r = await fetch(`/nq/website/memberapi/${build}/metadata?movieid=${want}`, { credentials: "include" });
    if (!r.ok) return null;
    const j = await r.json();
    return fromVideo(j.video, want);
  }

  // A Netflix não deixa a capa ao alcance do player; ela vem de um catálogo aberto, pelo nome, através da
  // parte da extensão que pode falar com outros sites (ponte.js e fundo.js).
  let asks = 0;
  function poster(name, movie) {
    return new Promise((done) => {
      const n = ++asks;
      const heard = (e) => {
        if (e.source !== window || e.data?.netflixMidia !== "capa-pronta" || e.data.n !== n) return;
        removeEventListener("message", heard);
        done(e.data.art || null);
      };
      addEventListener("message", heard);
      postMessage({ netflixMidia: "capa", n, name, movie }, location.origin);
      setTimeout(() => {
        removeEventListener("message", heard);
        done(null);
      }, 8000);
    });
  }

  // Último recurso: o título que aparece com os controles do player.
  function fromScreen() {
    const t = document.querySelector('[data-uia="video-title"]');
    if (!t) return null;
    const show = t.querySelector("h4")?.textContent?.trim();
    const parts = [...t.querySelectorAll("span")].map((s) => s.textContent.trim()).filter(Boolean);
    if (show) return { title: parts.length ? parts.join(" · ") : show, artist: parts.length ? show : "Netflix", album: "Netflix", art: null };
    const text = t.textContent.trim();
    return text ? { title: text, artist: "Netflix", album: "Netflix", art: null } : null;
  }

  function tell() {
    if (!meta || !("mediaSession" in navigator)) return;
    const now = navigator.mediaSession.metadata;
    const had = now && now.artwork && now.artwork.length > 0;
    if (now && now.title === meta.title && now.artist === meta.artist && had === !!meta.art) return;
    navigator.mediaSession.metadata = new MediaMetadata({
      title: meta.title,
      artist: meta.artist,
      album: meta.album,
      artwork: meta.art ? [{ src: meta.art, sizes: "512x512", type: "image/jpeg" }] : [],
    });
  }

  let asked = false;     // a Netflix já foi consultada para este vídeo (uma vez só)
  let looked = null;     // nome cuja capa já foi procurada

  async function tick() {
    const want = watching();
    if (want !== id) {
      // Outro episódio (o próximo entra sozinho) ou saiu do player.
      id = want;
      meta = null;
      sure = false;
      asked = false;
      looked = null;
    }
    if (!id) return;
    if (!sure && !busy) {
      busy = true;
      try {
        let found = fromPlayer(id);
        if (!found && !asked) {
          asked = true;
          found = await fromApi(id).catch(() => null);
        }
        if (watching() !== id) return;
        if (found) {
          meta = { ...found, art: found.art || meta?.art || null };
          console.debug(TAG, "da Netflix", meta);
        } else {
          const screen = fromScreen();
          if (screen && (!meta || screen.title !== meta.title)) {
            meta = { ...screen, art: meta?.art || null };
            console.debug(TAG, "da tela", meta);
          }
        }
        // Sem capa: a da série (ou do filme) pelo nome.
        if (meta && !meta.art) {
          const movie = meta.artist === "Netflix" || meta.artist.startsWith("Filme");
          const name = movie ? meta.title : meta.artist;
          if (name !== looked) {
            looked = name;
            const art = await poster(name, movie);
            if (watching() !== id) return;
            if (art) meta = { ...meta, art };
            console.debug(TAG, "capa", name, art);
          }
        }
        sure = !!(meta && meta.art && (found || meta.artist !== "Netflix"));
      } finally {
        busy = false;
      }
    }
    tell();
  }

  setInterval(tick, 2000);
  tick();
})();
