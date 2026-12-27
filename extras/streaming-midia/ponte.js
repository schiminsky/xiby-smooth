// Leva os pedidos de capa da página da Netflix até fundo.js, que pode buscar em outros sites, e traz a resposta.
addEventListener("message", (e) => {
  if (e.source !== window || e.data?.netflixMidia !== "capa") return;
  const { n, name, movie } = e.data;
  chrome.runtime.sendMessage({ name, movie }, (art) => {
    void chrome.runtime.lastError;
    postMessage({ netflixMidia: "capa-pronta", n, art: art || null }, location.origin);
  });
});
