// Fenêtre de l'extension : choix de la sortie pour les fenêtres normales et pour
// la navigation privée, parmi celles que Cryptonaute annonce.

const DEFAUTS = { annuaire: 41080, normal: 0, prive: 0, normalNom: "", priveNom: "" };
const $ = (id) => document.getElementById(id);

function etat(texte, alerte) {
  $("etat").textContent = texte;
  $("etat").className = alerte ? "etat alerte" : "etat";
}

async function sorties(port) {
  const reponse = await fetch(`http://127.0.0.1:${port}/cryptonaute/sorties`, { cache: "no-store" });
  if (!reponse.ok) throw new Error(`réponse ${reponse.status}`);
  return (await reponse.json()).sorties || [];
}

function remplir(select, liste, choisi) {
  select.replaceChildren();
  const directe = new Option("Directe (sans Cryptonaute)", "0");
  select.add(directe);
  for (const s of liste) {
    const libelle = `${s.nom} — ${s.cible}${s.prete ? "" : " (indisponible)"}`;
    select.add(new Option(libelle, String(s.port)));
  }
  if (choisi && !liste.some((s) => s.port === choisi)) {
    select.add(new Option(`Port ${choisi} (introuvable)`, String(choisi)));
  }
  select.value = String(choisi || 0);
  select.sorties = liste;
}

async function afficher() {
  const c = await chrome.storage.local.get(DEFAUTS);
  $("annuaire").value = c.annuaire;
  const prive = await chrome.extension.isAllowedIncognitoAccess();
  $("prive").disabled = !prive;
  let liste = [];
  try {
    liste = await sorties(c.annuaire);
  } catch {
    // L'annuaire est servi par chaque sortie : on essaie celle des fenêtres normales.
    try {
      if (c.normal) liste = await sorties(c.normal);
    } catch {}
  }
  remplir($("normal"), liste, c.normal);
  remplir($("prive"), liste, c.prive);
  if (!liste.length) {
    etat("Cryptonaute est injoignable, ou aucune sortie n’existe. Créez-en une dans l’onglet « Applications ».", true);
  } else if (!prive) {
    etat("Pour choisir la sortie de la navigation privée, autorisez l’extension en navigation privée (Gérer l’extension › Autoriser en navigation privée).", true);
  } else {
    const control = await chrome.proxy.settings.get({});
    if (control.levelOfControl === "controlled_by_other_extensions") {
      etat("Une autre extension contrôle le proxy : désactivez-la pour utiliser Cryptonaute.", true);
    } else {
      etat(`${liste.filter((s) => s.prete).length} sortie(s) prête(s) sur ${liste.length}.`, false);
    }
  }
}

// La sortie est retenue par son port et par son nom (le port peut changer).
function choisir(cle) {
  return async (e) => {
    const port = Number(e.target.value);
    const s = (e.target.sorties || []).find((x) => x.port === port);
    await chrome.storage.local.set({ [cle]: port, [cle + "Nom"]: s ? s.nom : "" });
  };
}
$("normal").addEventListener("change", choisir("normal"));
$("prive").addEventListener("change", choisir("prive"));
$("annuaire").addEventListener("change", async (e) => {
  const port = Number(e.target.value);
  if (port >= 1024 && port <= 65535) {
    await chrome.storage.local.set({ annuaire: port });
    afficher();
  }
});

afficher();
