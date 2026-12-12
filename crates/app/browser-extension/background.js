// Cryptonaute — sorties réseau.
//
// Applique le proxy de la sortie choisie pour les fenêtres normales de ce profil
// (portée « regular ») et, séparément, pour sa navigation privée (portée
// « incognito_persistent », si l'extension y est autorisée). Le proxy SOCKS5 de
// Cryptonaute résout aussi les noms : aucune requête DNS ne part en dehors.
// La politique WebRTC empêche tout trafic UDP hors du proxy (fuite d'adresse IP).
//
// Une sortie est retenue par son nom : si Cryptonaute lui attribue un autre port
// (port automatique pris par un autre programme), l'extension le suit.

const DEFAUTS = { annuaire: 41080, normal: 0, prive: 0, normalNom: "", priveNom: "" };

function proxy(port) {
  return {
    mode: "fixed_servers",
    rules: { singleProxy: { scheme: "socks5", host: "127.0.0.1", port } },
  };
}

async function regler(scope, port, herite) {
  if (port) {
    await chrome.proxy.settings.set({ scope, value: proxy(port) });
    await chrome.privacy.network.webRTCIPHandlingPolicy.set({ scope, value: "disable_non_proxied_udp" });
  } else if (herite) {
    // Navigation privée sans sortie : connexion directe, et non celle des fenêtres normales.
    await chrome.proxy.settings.set({ scope, value: { mode: "direct" } });
    await chrome.privacy.network.webRTCIPHandlingPolicy.clear({ scope });
  } else {
    await chrome.proxy.settings.clear({ scope });
    await chrome.privacy.network.webRTCIPHandlingPolicy.clear({ scope });
  }
}

// Annuaire des sorties, servi par chacune d'elles.
async function annuaire(ports) {
  for (const port of ports) {
    if (!port) continue;
    try {
      const r = await fetch(`http://127.0.0.1:${port}/cryptonaute/sorties`, { cache: "no-store" });
      if (r.ok) return (await r.json()).sorties || [];
    } catch {}
  }
  return null;
}

// Met à jour les ports des sorties choisies d'après leur nom.
async function suivre(c) {
  const liste = await annuaire([c.annuaire, c.normal, c.prive, 41080]);
  if (!liste) return c;
  const maj = {};
  for (const [cle, nom] of [["normal", c.normalNom], ["prive", c.priveNom]]) {
    const s = nom && liste.find((x) => x.nom === nom);
    if (s && s.port !== c[cle]) maj[cle] = s.port;
  }
  if (liste.length && !liste.some((s) => s.port === c.annuaire)) maj.annuaire = liste[0].port;
  if (Object.keys(maj).length) await chrome.storage.local.set(maj);
  return { ...c, ...maj };
}

async function appliquer() {
  const c = await suivre(await chrome.storage.local.get(DEFAUTS));
  await regler("regular", c.normal, false);
  if (await chrome.extension.isAllowedIncognitoAccess()) {
    await regler("incognito_persistent", c.prive, Boolean(c.normal));
  }
}

chrome.runtime.onInstalled.addListener(appliquer);
chrome.runtime.onStartup.addListener(appliquer);
chrome.storage.onChanged.addListener(appliquer);
// Vérifie régulièrement que les ports des sorties n'ont pas changé.
chrome.alarms.create("suivre", { periodInMinutes: 1 });
chrome.alarms.onAlarm.addListener(appliquer);
