// Acha a capa de uma série ou de um filme pelo nome, em catálogos abertos: TVmaze (séries, animes,
// documentários em série) e a Wikipédia (filmes, e o que o TVmaze não tiver).
const cache = new Map();

async function tvmaze(name) {
  const r = await fetch(`https://api.tvmaze.com/singlesearch/shows?q=${encodeURIComponent(name)}`);
  if (!r.ok) return null;
  const j = await r.json();
  return j.image?.original || j.image?.medium || null;
}

// A imagem principal do primeiro artigo que a busca acha, em português e depois em inglês.
async function wikipedia(name, hint) {
  for (const [lang, word] of [["pt", hint.pt], ["en", hint.en]]) {
    for (const q of [`${name} ${word}`, name]) {
      const u = `https://${lang}.wikipedia.org/w/api.php?action=query&generator=search&gsrsearch=${encodeURIComponent(q)}&gsrlimit=1&prop=pageimages&piprop=original&format=json&origin=*`;
      const r = await fetch(u);
      if (!r.ok) continue;
      const j = await r.json();
      const page = Object.values(j.query?.pages || {})[0];
      if (page?.original?.source) return page.original.source;
    }
  }
  return null;
}

chrome.runtime.onMessage.addListener((m, _from, reply) => {
  if (!m?.name) return;
  const key = (m.movie ? "filme:" : "serie:") + m.name.toLowerCase();
  if (cache.has(key)) {
    reply(cache.get(key));
    return;
  }
  (async () => {
    let art = null;
    try {
      art = m.movie
        ? await wikipedia(m.name, { pt: "filme", en: "film" })
        : (await tvmaze(m.name)) || (await wikipedia(m.name, { pt: "série", en: "series" }));
    } catch {}
    cache.set(key, art);
    reply(art);
  })();
  return true;
});
