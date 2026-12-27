// Para os outros serviços: quando o site não diz ao Windows o que está passando (ou diz só o próprio nome),
// o título sai do nome da página e a capa vem do mesmo catálogo aberto que a Netflix usa.
// Um site que já informa direito fica como está.
(() => {
  const TAG = "[streaming-midia]";
  const SITES = {
    "primevideo.com": "Prime Video",
    "amazon.com": "Prime Video",
    "disneyplus.com": "Disney+",
    "max.com": "Max",
    "hbomax.com": "Max",
    "crunchyroll.com": "Crunchyroll",
    "globoplay.globo.com": "Globoplay",
    "paramountplus.com": "Paramount+",
    "tv.apple.com": "Apple TV+",
    "mubi.com": "MUBI",
  };
  const host = location.hostname;
  const brand = Object.entries(SITES).find(([d]) => host === d || host.endsWith("." + d))?.[1];
  if (!brand || !("mediaSession" in navigator)) return;

  let mine = null; // o que nós pusemos, para não confundir com o que o site pôs
  let name = null;
  let art = null;
  let looked = null;
  let busy = false;

  const playing = () => [...document.querySelectorAll("video")].some((v) => !v.paused && v.readyState > 2);
  const same = (a, b) => a.trim().toLowerCase() === b.trim().toLowerCase();

  // O site já disse algo que preste?
  function told() {
    const m = navigator.mediaSession.metadata;
    return !!(m && m !== mine && m.title && !same(m.title, brand) && !same(m.title, document.title));
  }

  // "Assistir The Boys | Prime Video" -> "The Boys".
  function title() {
    const og = document.querySelector('meta[property="og:title"]')?.content || "";
    let t = (og || document.title || "").trim();
    const b = brand.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    t = t.replace(new RegExp(`^${b}\\s*[:|\\-–—]\\s*`, "i"), "");
    t = t.replace(new RegExp(`\\s*[|\\-–—:]\\s*(watch on |assista (no |na )?|assistir (no |na )?)?${b}.*$`, "i"), "");
    t = t.replace(/^(watch|assista|assistir|ver)\s+/i, "").trim();
    return t && !same(t, brand) ? t : null;
  }

  let asks = 0;
  function poster(q) {
    return new Promise((done) => {
      const n = ++asks;
      const heard = (e) => {
        if (e.source !== window || e.data?.netflixMidia !== "capa-pronta" || e.data.n !== n) return;
        removeEventListener("message", heard);
        done(e.data.art || null);
      };
      addEventListener("message", heard);
      postMessage({ netflixMidia: "capa", n, name: q, movie: false }, location.origin);
      setTimeout(() => {
        removeEventListener("message", heard);
        done(null);
      }, 8000);
    });
  }

  async function tick() {
    if (busy || !playing() || told()) return;
    const t = title();
    if (!t) return;
    if (t !== name) {
      name = t;
      art = null;
    }
    if (!art && looked !== t) {
      busy = true;
      looked = t;
      try {
        art = (await poster(t)) || document.querySelector('meta[property="og:image"]')?.content || null;
        console.debug(TAG, brand, t, art);
      } finally {
        busy = false;
      }
    }
    const now = navigator.mediaSession.metadata;
    if (now === mine && mine && mine.title === name && (mine.artwork.length > 0) === !!art) return;
    mine = new MediaMetadata({ title: name, artist: brand, album: brand, artwork: art ? [{ src: art, sizes: "512x512" }] : [] });
    navigator.mediaSession.metadata = mine;
  }

  setInterval(tick, 2000);
})();
